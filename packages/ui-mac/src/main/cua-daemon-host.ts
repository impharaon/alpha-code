// 桌面操控守护宿主(DESIGN-computer-use §4.2、§5)。在 Electron main、引擎围栏之外托管随包的 cua-driver:
//   · 应用启动只建一个恒定的本机端点(Darwin:/tmp 下 0700 私有目录里的 0600 套接字,长度 ≤ 103 字节;Win32:127.0.0.1 随机端口),
//     不派生任何驱动进程;引擎每次拉起桥接服务时由 reach() 向这里取一次端点与 256 位令牌(吊销即失效)。
//   · 第一次真正的工具调用才单飞拉起 `cua-driver serve`(main 一直握着它的 stdin,父进程没了它就退),再按
//     `(generation, sessionID)` 拉起 `cua-driver mcp --embedded --socket` 代理,经 stdio MCP 转发 —— 会话之间快照互不串扰。
//   · 包停用 / 应用退出:epoch 递增(迟到的启动完成后自毁),全部子进程结束,私有目录删除。
//   · 缺系统权限:按上游线上码判,再用 `check_permissions {prompt:false}` 在同一代理里实时探出缺哪一项;每项本次应用生命周期只
//     注册 / 打开设置页一次;下一次调用(距上次派生 ≥ 1500 ms)换新一代子进程,新进程读到最新授权,无需重启应用。
//   · 执行中途断开不重放:返回中断提示,下一次调用拉起新进程。
//   · 每次调用记下进门时的 epoch;每个 await 之后都核对包仍启用、epoch 未变,否则收掉这次拉起的代理并回「已关闭」。
//     换代串行:新一代守护等上一代收完才派生;在途启动若被换代取代,自毁后这次调用重来一次。
//   · 会话删除 / 归档(releaseSession)立即结束该会话在各代的代理,不等空闲回收。
import { Client } from "@modelcontextprotocol/client"
import { StdioClientTransport, getDefaultEnvironment } from "@modelcontextprotocol/client/stdio"
import { spawn, type ChildProcess } from "node:child_process"
import { randomBytes, timingSafeEqual } from "node:crypto"
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs"
import net from "node:net"
import path from "node:path"
import {
  COMPUTER_USE_DISABLED_NOTE,
  COMPUTER_USE_INTERRUPTED_NOTE,
  COMPUTER_USE_PERMISSION_NOTES,
  cuaDriverEnvironment,
  decodeCuaHostCallRequest,
  isComputerUseExposedTool,
  stripOutputFileArguments,
  type CuaHostCallRequestV1,
  type CuaHostCallResponseV1,
  type CuaPermissionItem,
} from "../../../ext/host/shared/computer-use-service"

/** 上游线上码(`structuredContent.code` / `structuredContent.refusal.code`)里表示缺系统权限的那几个(cua-driver-core server.rs:198-210)。 */
const PERMISSION_CODES = new Set(["permission_denied", "accessibility_permission_denied", "screen_recording_permission_denied", "tcc_permission_denied", "permissions_pending", "permission_required"])
const DIRECT_ITEM: Record<string, CuaPermissionItem> = { accessibility_permission_denied: "accessibility", screen_recording_permission_denied: "screen-recording" }
/** macOS `sun_path[104]` 含结尾 NUL。 */
const MAX_SOCKET_PATH = 103
const REFRESH_INTERVAL_MS = 1500
const IDLE_MS = 5 * 60_000
const READY_TIMEOUT_MS = 15_000
const CALL_TIMEOUT_MS = 5 * 60_000

export interface CuaDaemonHostOptions {
  platform: "darwin" | "win32"
  /** `<resources>/cua-driver/cua-driver[.exe]`。 */
  executable: string
  /** CUA_DRIVER_RS_HOME 与 XDG_*_HOME(应用受管目录)。 */
  runtimeDir: string
  /** CUA_DRIVER_HOST_BUNDLE_ID(本渠道 appId)。 */
  bundleId: string
  /** `package:computer-use` 是否已安装且启用(已提交的运行时快照)。 */
  enabled(): boolean
  /** macOS:辅助功能注册(isTrustedAccessibilityClient(true))与打开隐私设置页。 */
  permissions: { registerAccessibility(): void; openSettings(item: CuaPermissionItem): void }
  log(message: string, extra?: Record<string, unknown>): void
  now?(): number
  /** Darwin 私有目录的父目录;默认 /tmp(路径短,恒 ≤ 103 字节)。 */
  tmpRoot?: string
}

type Proxy = { client: Client; transport: StdioClientTransport; idle?: ReturnType<typeof setTimeout> }
type Daemon = { generation: number; endpoint: string; child: ChildProcess; ready: Promise<void> }
/** 一次在途启动完成时它那一代已被换掉(另一次调用触发了换代):自毁,调用方在新一代上重来。 */
class Superseded extends Error {}
const DISABLED: CuaHostCallResponseV1 = { ok: false, code: "package_disabled", message: COMPUTER_USE_DISABLED_NOTE }

export type CuaDaemonHost = ReturnType<typeof createCuaDaemonHost>

export function createCuaDaemonHost(options: CuaDaemonHostOptions) {
  const now = options.now ?? Date.now
  const tokens = new Set<string>()
  const proxies = new Map<string, Promise<Proxy>>()
  const prompted = new Set<CuaPermissionItem>()
  let server: net.Server | undefined
  let endpoint: string | undefined
  let runDir: string | undefined
  let generation = 0
  let epoch = 0
  let daemon: Daemon | undefined
  let starting: { epoch: number; promise: Promise<Daemon> } | undefined
  let retirement: Promise<void> | undefined
  let lastSpawn = 0
  let needsPermissionRefresh = false
  let stopped = false

  const environment = () => ({ ...getDefaultEnvironment(), ...cuaDriverEnvironment(options.runtimeDir, options.bundleId) })
  const daemonEndpoint = (gen: number) =>
    options.platform === "win32" ? `\\\\.\\pipe\\cp-cua-${process.pid}-${gen}` : path.join(runDir!, `d-${gen}.sock`)

  /** 只建监听,不派生进程。 */
  async function start(): Promise<string> {
    if (endpoint) return endpoint
    server = net.createServer((socket) => serve(socket))
    if (options.platform === "win32") {
      await new Promise<void>((resolve, reject) => { server!.once("error", reject); server!.listen(0, "127.0.0.1", () => resolve()) })
      endpoint = `tcp://127.0.0.1:${(server.address() as net.AddressInfo).port}`
    } else {
      runDir = realpathSync(mkdtempSync(path.join(options.tmpRoot ?? "/tmp", "cp-cua-")))
      chmodSync(runDir, 0o700)
      const socket = path.join(runDir, "h.sock")
      if (Buffer.byteLength(socket) > MAX_SOCKET_PATH) throw new Error(`computer-use host socket path is ${Buffer.byteLength(socket)} bytes`)
      await new Promise<void>((resolve, reject) => { server!.once("error", reject); server!.listen(socket, () => resolve()) })
      chmodSync(socket, 0o600)
      endpoint = `unix://${socket}`
    }
    return endpoint
  }

  /** 单次启动授权:恒定端点 + 256 位令牌;Darwin 还给出要放行的套接字路径。 */
  function grant() {
    if (!endpoint) throw new Error("computer-use host is not listening")
    const token = randomBytes(32).toString("hex")
    tokens.add(token)
    return {
      endpoint,
      token,
      unixSockets: endpoint.startsWith("unix://") ? [endpoint.slice("unix://".length)] : [],
      revoke: () => void tokens.delete(token),
    }
  }

  function authorized(token: string) {
    const presented = Buffer.from(token)
    for (const live of tokens) {
      const expected = Buffer.from(live)
      if (expected.length === presented.length && timingSafeEqual(expected, presented)) return true
    }
    return false
  }

  function serve(socket: net.Socket) {
    let buffer = ""
    socket.setEncoding("utf8")
    socket.on("error", () => socket.destroy())
    socket.on("data", (chunk: string) => {
      buffer += chunk
      const end = buffer.indexOf("\n")
      if (end < 0) return
      const line = buffer.slice(0, end)
      buffer = ""
      let request: CuaHostCallRequestV1 | undefined
      try { request = decodeCuaHostCallRequest(JSON.parse(line)) } catch { request = undefined }
      const answer = request ? call(request) : Promise.resolve<CuaHostCallResponseV1>({ ok: false, code: "unauthorized", message: "invalid request" })
      void answer.then((response) => { if (!socket.destroyed) socket.end(`${JSON.stringify(response)}\n`) })
    })
  }

  async function call(request: CuaHostCallRequestV1): Promise<CuaHostCallResponseV1> {
    if (!authorized(request.token)) return { ok: false, code: "unauthorized", message: "invalid computer-use token" }
    // 进门时的 epoch:之后任何一个 await 回来,包被停用或 epoch 变了(停包 / 退出)都不再派生、不再转发。
    const entry = epoch
    const live = () => !stopped && options.enabled() && epoch === entry
    if (!live()) return DISABLED
    if (!isComputerUseExposedTool(request.name)) return { ok: false, code: "tool_not_allowed", message: `Unknown tool: ${request.name}` }
    const args = stripOutputFileArguments(request.arguments)
    const session = request.sessionID ?? "default"
    if (needsPermissionRefresh && now() - lastSpawn >= REFRESH_INTERVAL_MS) {
      needsPermissionRefresh = false
      await retire()
      if (!live()) return DISABLED
    }
    let opened: { key: string; generation: number; proxy: Proxy } | undefined
    for (let attempt = 0; !opened; attempt++) {
      try {
        opened = await proxyFor(session)
      } catch (error) {
        if (!live()) return DISABLED
        if (error instanceof Superseded && attempt === 0) continue
        options.log("computer-use daemon failed to start", { error: String(error) })
        return { ok: false, code: "daemon_error", message: `桌面操控服务没能启动:${error instanceof Error ? error.message : String(error)}` }
      }
      if (!live()) {
        await discard(opened.key)
        return DISABLED
      }
      // 拿到代理时它那一代已被换掉(另一次调用换了代):收掉它,在新一代上重来一次。
      if (opened.generation !== daemon?.generation && attempt === 0) {
        await discard(opened.key)
        opened = undefined
      }
    }
    const { key, proxy } = opened
    touch(session, proxy)
    let result: Awaited<ReturnType<Client["callTool"]>>
    try {
      result = await proxy.client.callTool({ name: request.name, arguments: args }, { timeout: CALL_TIMEOUT_MS })
    } catch (error) {
      if (!live()) return DISABLED
      // §5 第 3 条:中途断开不重放;这一代的会话代理作废,下一次调用重新拉起。
      options.log("computer-use call interrupted", { tool: request.name, error: String(error) })
      await dropProxy(session)
      return { ok: false, code: "daemon_error", message: COMPUTER_USE_INTERRUPTED_NOTE }
    }
    if (!live()) {
      await discard(key)
      return DISABLED
    }
    if (options.platform === "darwin") {
      // 直接问 check_permissions 的结果本身就是权限快照(不报错、没有线上码):缺哪项同样引导一次并标记换代,原结果照常交回。
      if (request.name === "check_permissions") {
        const missing = missingPermissions(result.structuredContent)
        if (missing?.length) guide(missing)
      } else {
        const code = wireCode(result)
        if (code && PERMISSION_CODES.has(code)) {
          const missing = DIRECT_ITEM[code] ? [DIRECT_ITEM[code]!] : await probeMissing(proxy)
          if (!live()) {
            await discard(key)
            return DISABLED
          }
          // 探针说什么都不缺(上游别的拒绝)⇒ 原结果照常交回。
          if (missing?.length !== 0) {
            guide(missing ?? [])
            return { ok: false, code: "permission_required", message: COMPUTER_USE_PERMISSION_NOTES[missing?.[0] ?? "unknown"] }
          }
        }
      }
    }
    return { ok: true, result: { content: (result.content ?? []) as Record<string, unknown>[], ...(result.structuredContent ? { structuredContent: result.structuredContent as Record<string, unknown> } : {}), ...(result.isError ? { isError: true } : {}) } }
  }

  /** 缺 macOS 系统权限:标记下一次调用换代;每项本次应用生命周期只注册 / 打开设置页一次。 */
  function guide(missing: readonly CuaPermissionItem[]) {
    needsPermissionRefresh = true
    for (const item of missing) {
      if (prompted.has(item)) continue
      prompted.add(item)
      try {
        if (item === "accessibility") options.permissions.registerAccessibility()
        options.permissions.openSettings(item)
      } catch (error) {
        options.log("computer-use permission guide failed", { item, error: String(error) })
      }
    }
  }

  /** 子进程实时探针:同一代理里只读地问一次 check_permissions(prompt:false),不弹系统框。探不出 ⇒ undefined。 */
  async function probeMissing(proxy: Proxy): Promise<CuaPermissionItem[] | undefined> {
    try {
      return missingPermissions((await proxy.client.callTool({ name: "check_permissions", arguments: { prompt: false } })).structuredContent)
    } catch {
      return undefined
    }
  }

  async function proxyFor(session: string): Promise<{ key: string; generation: number; proxy: Proxy }> {
    const current = await ensureDaemon()
    const key = `${current.generation}:${session}`
    let pending = proxies.get(key)
    if (!pending) {
      pending = (async () => {
        const transport = new StdioClientTransport({
          command: options.executable,
          args: ["mcp", "--embedded", "--socket", current.endpoint],
          env: environment(),
          stderr: "pipe",
        })
        const client = new Client({ name: "codepuppy-computer-use", version: "1.0.0" })
        await client.connect(transport)
        return { client, transport }
      })()
      proxies.set(key, pending)
      pending.catch(() => proxies.delete(key))
    }
    return { key, generation: current.generation, proxy: await pending }
  }

  /** 收掉一个代理(只这一个 key)。 */
  async function discard(key: string) {
    const pending = proxies.get(key)
    if (!pending) return
    proxies.delete(key)
    await closeProxy(pending)
  }

  function touch(session: string, proxy: Proxy) {
    if (proxy.idle) clearTimeout(proxy.idle)
    proxy.idle = setTimeout(() => void dropProxy(session), IDLE_MS)
    proxy.idle.unref?.()
  }

  /** 结束一个会话在各代的代理(key 是 `代号:会话`,按冒号后整段比,不按后缀)。 */
  async function dropProxy(session: string) {
    for (const [key, pending] of [...proxies]) {
      if (key.slice(key.indexOf(":") + 1) !== session) continue
      proxies.delete(key)
      await closeProxy(pending)
    }
  }

  async function closeProxy(pending: Promise<Proxy>) {
    const proxy = await pending.catch(() => undefined)
    if (!proxy) return
    if (proxy.idle) clearTimeout(proxy.idle)
    await proxy.client.close().catch(() => undefined)
    await proxy.transport.close().catch(() => undefined)
  }

  /** 单飞:并发调用共享同一次启动;epoch 变了(停包 / 退出)⇒ 启动完成后立即自毁。 */
  function ensureDaemon(): Promise<Daemon> {
    if (daemon) {
      const live = daemon
      return live.ready.then(() => live)
    }
    if (starting && starting.epoch === epoch) return starting.promise
    const mine = epoch
    const promise = (async () => {
      // 换代串行:上一代(守护 + 会话代理)收完才派生下一代。
      while (retirement) await retirement
      if (mine !== epoch || stopped) throw new Error("computer use was turned off while it was starting")
      const gen = generation
      const where = daemonEndpoint(gen)
      const child = spawn(options.executable, ["serve", "--socket", where, "--permission-mode", "standard", "--no-permissions-gate", "--grant", "existing-profile"], {
        env: environment(),
        stdio: ["pipe", "ignore", "pipe"],
        windowsHide: true,
      })
      lastSpawn = now()
      const started: Daemon = { generation: gen, endpoint: where, child, ready: waitForEndpoint(where, child) }
      child.stderr?.on("data", (chunk: Buffer) => options.log("cua-driver", { stderr: chunk.toString().slice(0, 2000) }))
      child.on("exit", (code, signal) => {
        if (daemon === started) {
          daemon = undefined
          generation++
          void closeGeneration(gen)
        }
        options.log("cua-driver serve exited", { generation: gen, code, signal })
      })
      try {
        await started.ready
      } catch (error) {
        child.kill()
        throw error
      }
      if (mine !== epoch || stopped) {
        child.kill()
        throw new Error("computer use was turned off while it was starting")
      }
      if (gen !== generation) {
        child.kill()
        throw new Superseded("a newer generation replaced this start")
      }
      daemon = started
      return started
    })()
    starting = { epoch: mine, promise }
    promise.finally(() => { if (starting?.promise === promise) starting = undefined }).catch(() => undefined)
    return promise
  }

  function waitForEndpoint(where: string, child: ChildProcess): Promise<void> {
    const deadline = now() + READY_TIMEOUT_MS
    return new Promise((resolve, reject) => {
      let exited = false
      child.once("exit", () => { exited = true })
      const attempt = () => {
        if (exited) return reject(new Error("cua-driver exited before it was ready"))
        const socket = net.connect({ path: where })
        socket.once("connect", () => { socket.destroy(); resolve() })
        socket.once("error", () => {
          socket.destroy()
          if (now() > deadline) return reject(new Error("cua-driver did not open its endpoint in time"))
          setTimeout(attempt, 100)
        })
      }
      attempt()
    })
  }

  async function closeGeneration(gen: number) {
    for (const [key, pending] of [...proxies]) {
      if (!key.startsWith(`${gen}:`)) continue
      proxies.delete(key)
      await closeProxy(pending)
    }
  }

  /** 结束当前一代(守护 + 全部会话代理),下一次调用以新一代拉起;多次换代按先后串行。 */
  function retire(): Promise<void> {
    const current = daemon
    daemon = undefined
    const gen = generation
    generation++
    const previous = retirement
    const done = (async () => {
      await previous
      await closeGeneration(gen)
      if (current) await killChild(current.child)
    })()
    retirement = done
    void done.finally(() => { if (retirement === done) retirement = undefined }).catch(() => undefined)
    return done
  }

  function killChild(child: ChildProcess): Promise<void> {
    if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve()
    return new Promise((resolve) => {
      const timer = setTimeout(() => { child.kill("SIGKILL"); resolve() }, 3000)
      child.once("exit", () => { clearTimeout(timer); resolve() })
      child.stdin?.end()
      child.kill()
    })
  }

  /** 已提交的包状态变了:停用 / 卸载 ⇒ 取消在途启动、结束全部子进程。 */
  async function packagesChanged() {
    if (options.enabled()) return
    epoch++
    await retire()
  }

  async function stop() {
    if (stopped) return
    stopped = true
    epoch++
    tokens.clear()
    await retire()
    await new Promise<void>((resolve) => (server ? server.close(() => resolve()) : resolve()))
    if (runDir) rmSync(runDir, { recursive: true, force: true })
  }

  /** 会话删除 / 归档:立即结束这个会话在各代的代理。 */
  async function releaseSession(sessionID: string) {
    await dropProxy(sessionID)
  }

  /** 测试与诊断:当前活着的驱动进程 pid。 */
  function children() {
    return { daemon: daemon?.child.pid, generation, sessions: [...proxies.keys()] }
  }

  return { start, grant, call, packagesChanged, releaseSession, stop, children }
}

/** check_permissions 的权限快照(`accessibility` / `screen_recording` 两个布尔)里缺哪几项;不是这个形状 ⇒ undefined。 */
function missingPermissions(structured: unknown): CuaPermissionItem[] | undefined {
  const status = structured as Record<string, unknown> | undefined
  if (typeof status?.accessibility !== "boolean" || typeof status.screen_recording !== "boolean") return undefined
  return [...(status.accessibility ? [] : ["accessibility" as const]), ...(status.screen_recording ? [] : ["screen-recording" as const])]
}

/** 上游线上码:`structuredContent.code`,或 `structuredContent.refusal.code`。 */
function wireCode(result: { structuredContent?: unknown }): string | undefined {
  const structured = result.structuredContent as { code?: unknown; refusal?: { code?: unknown } } | undefined
  if (typeof structured?.code === "string") return structured.code
  if (typeof structured?.refusal?.code === "string") return structured.refusal.code
  return undefined
}

/** main 的唯一实例(index.ts 启动时装上,退出链停掉);每代引擎的启动授权从这里取。 */
let current: CuaDaemonHost | undefined
export function installCuaDaemonHost(host: CuaDaemonHost | undefined) {
  current = host
}
export function currentCuaDaemonHost(): CuaDaemonHost | undefined {
  return current
}

/** 受管运行目录(CUA_DRIVER_RS_HOME / XDG_*_HOME):连接器运行时根下的第一方缓存区。 */
export function cuaRuntimeDirectory(connectorRuntime: string) {
  const dir = path.join(connectorRuntime, "first-party-cache", "codepuppy-computer-use")
  mkdirSync(dir, { recursive: true })
  return dir
}
