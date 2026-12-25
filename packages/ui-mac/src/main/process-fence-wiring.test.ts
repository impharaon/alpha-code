import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { normalizeEngineConfigDocument, checkEngineConfigDocument, configureMainEngineStorage } from "../../test-component/codepuppy-bootstrap-fixture"
import { engineGlobalConfigDirectory } from "./engine-paths"
import { writeMigrationRecord } from "./sovereignty-migration"
import { planPackageManagerCaches } from "./process-fence-plan"
// REQ-159 (`#1321`) —— main 侧接线:生产 spawnLocalServer 在 fork 前做围栏计划,把它放进线上的 start 命令;
// 计划做不出来 ⇒ **这一代 fork 被拒**(fail-closed,原因可读),fork 一次都不发生。
//
// harness 与 sidecar-stop.test.ts 同形(mock electron / logging / store,假子进程记录线上消息)。
// 围栏本身(真 .node / 真 seatbelt)的判据在 process-fence-apply.test.ts;计划器的判据在
// process-fence-plan.test.ts;这里只守「计划 → 线上命令 → 拒 fork」这三跳。
//
// sidecar.ts 顶层的 registerHooks / getParentPort() 让它结构上无法被 import,所以「sidecar 收到命令后
// 第一件事就是 apply、缺席即拒」这一跳只能锚源码(文末 ANCHOR,不是闸门;行为判据是 apply 测试里的
// C1–C5 —— 那五种失败都是 installProcessFence 抛出去、经 start() 的 catch 变成 error IPC + exit(1))。
//
// `#1337`(REQ-137)在同一条线上多守三跳(darwin):策略代理先于计划起来,端口进计划器 + 整份改写进 fork 的 env
// (用户自己的 HTTP(S)_PROXY / NO_PROXY 不能存活 —— 唯一通路);代理起不来 ⇒ 拒 fork、零 fork;缺省提供者真起监听。
// 非 darwin:没有围栏就不装策略层 —— 不起代理、env 照旧。

import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { EventEmitter } from "node:events"
import { createHash } from "node:crypto"
import * as fs from "node:fs"
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import * as http from "node:http"
import * as net from "node:net"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { mockElectron } from "../../test-component/electron-mock"
import { CODEPUPPY_OFFICE_CONNECTORS, codepuppyOfficeInstallCommand, type CodePuppyOfficeFormat } from "../../../ext/host/shared/office-advisories"
import { buildOfficeRuntime, OFFICE_READER_SAMPLE_SCRIPT } from "../../../ext/scripts/build-office-runtime"
import { startEgressPolicyProxy, type EgressLogRecord, type EgressProxyHandle } from "./network-egress-proxy"
import { PACKAGE_MANAGERS_DIRNAME, renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"
import { packageStoreFixture, seedInstalledPackage } from "../../test-component/package-store-fixture"
import { installCustomMcp } from "./packages-store/custom"

const appEvents = new EventEmitter()

// `#1394`:electron 的 mock 只多给 store.ts / electron-store 要的三样(app.getPath / app.getVersion / ipcMain.on)+ default 导出,
// 于是 **生产的 store.ts + 真 electron-store** 在这里跑,`opencode.global.dat` 是真文件 —— 末尾那条端到端用例要真写它。
const electronMock = {
  app: {
    isPackaged: false,
    on: appEvents.on.bind(appEvents),
    off: appEvents.off.bind(appEvents),
    getPath: (name: string) => (name === "userData" ? userDataPath : join(userDataPath, name)),
    getVersion: () => "0.0.0-test",
  },
  utilityProcess: {
    fork: () => {
      throw new Error("unexpected utilityProcess.fork")
    },
  },
  BrowserWindow: class {},
  dialog: {},
  ipcMain: { handle: () => {}, on: () => {} },
}
mock.module("virtual:opencode-server", () => ({ normalizeEngineConfigDocument, checkEngineConfigDocument }))
mockElectron(() => electronMock)
const logLines: string[] = []
mock.module("./logging", () => ({
  getLogger: () => ({ log: (line: unknown) => void logLines.push(String(line)), warn: () => {}, error: () => {} }),
  write: () => {},
  rotateServerLogs: () => {},
}))
// `#1667`(裁决 r3 第 2 条之后):自定义节点只在有可用 key 时注入、才进出网授权。`#1392` 那条用例的节点要带 key ——
// key 走生产的钥匙串库(store → fork 前 customProviderSecretValues → syncSecretFiles 写 key 文件);只把库那一个 Electron
// 接缝换成能落盘的假钥匙串,与 server.test.ts 同形(codepuppy-keychain-backend.ts 抬头写明测试替换的就是它)。
mock.module("./codepuppy-keychain-backend", () => ({
  keychainBackend: () => ({
    isEncryptionAvailable: () => true,
    encryptString: (value: string) => Buffer.from(value, "utf8"),
    decryptString: (value: Buffer) => value.toString("utf8"),
  }),
}))

// 陷阱:`await import("./server")` 必须排在 mock.module("electron", ...) **之后**,否则真 electron 会被拉起来。
const { spawnLocalServer } = await import("./server")
const { clearByokKeys, initByokKeys, storeByokKey } = await import("./codepuppy-byok-keys")
const { creditDanglingSweepForSpawn, resetDanglingSweepLatchForTests } = await import("./dangling-sweep-latch")
const { SIDECAR_EGRESS_NO_PROXY, sidecarEgressProxyEnv } = await import("../../../ext/host/main/sidecar-env")
const { preferAppEnv, prepareShellProbeFence } = await import("./server")
const { isEgressAuthorizedForSidecar, setConfiguredEgressDestinations } = await import("./network-egress-derived")
const { writeCustomProviderTruth } = await import("./custom-provider-truth-write")
const { __resetIgnoredConfigProvidersLogForTests } = await import("./server")
const { getStore } = await import("./store")
const { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import("../../../ext/host/main/codepuppy-environment")
const { bootFenceWorkspaceTruth, fenceWorkspaceTruthPath, readWorkspaceTruth, writeWorkspaceTruth } = await import("./process-fence-workspaces")
const { GLOBAL_RENDERER_STORE, TABS_INFO_KEY, TABS_KEY, TABS_RECENT_KEY } = await import("../../../ext/host/main/process-fence-profile")

const darwin = process.platform === "darwin"
/** 假代理提供者:不起监听,只给端口(默认接线的真监听在末尾那条用例里验)。 */
const fakeEgress = (port = 4433) => async () => ({ port })

class RecordingChild extends EventEmitter {
  stdout = new EventEmitter()
  stderr = new EventEmitter()
  wire: unknown[] = []
  /** `#1322`:假 sidecar 对 write-probe 的回答;undefined = 不回(让 main 侧超时)。 */
  probeAnswer: ((directory: string) => { outcome: "writable" | "denied" | "unknown"; detail?: string }) | undefined = (directory) =>
    directory.startsWith("/inside") ? { outcome: "writable" } : { outcome: "denied", detail: "write EPERM: operation not permitted" }
  postMessage(message: unknown) {
    this.wire.push(message)
    if ((message as { type?: unknown }).type === "start") queueMicrotask(() => this.emit("message", { type: "ready" }))
    if ((message as { type?: unknown }).type === "stop") queueMicrotask(() => this.emit("exit", 0))
    if ((message as { type?: unknown }).type === "write-probe" && this.probeAnswer) {
      const { id, directory } = message as { id: number; directory: string }
      const answer = this.probeAnswer(directory)
      queueMicrotask(() => this.emit("message", { type: "write-probe-result", id, ...answer }))
    }
  }
  kill() {
    queueMicrotask(() => this.emit("exit", 0))
  }
}

let ledgerClosed = false
let ledger: ReturnType<typeof packageStoreFixture>
let userDataPath = ""
const savedEnv: Record<string, string | undefined> = {}
const managedEnv = ["SHELL", "CODEPUPPY_SECRETS_DISABLE", "CODEPUPPY_GLOBAL_DIR", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "no_proxy", "ALL_PROXY", "all_proxy"] as const

const setManagedEnv = (values: Record<string, string | undefined>) => {
  for (const key of managedEnv) {
    const value = values[key]
    if (value === undefined) delete process.env[key]
    else process.env[key] = value
  }
}

/** Runs what a case only prepares with the network settings the tests were started with; `beforeEach` takes them from the case. */
async function asStarted<T>(prepare: () => Promise<T>): Promise<T> {
  const own = Object.fromEntries(managedEnv.map((key) => [key, process.env[key]]))
  setManagedEnv(savedEnv)
  try {
    return await prepare()
  } finally {
    setManagedEnv(own)
  }
}

beforeEach(() => {
  userDataPath = mkdtempSync(join(tmpdir(), "fence-wiring-"))
  configureMainEngineStorage(userDataPath,engineGlobalConfigDirectory(userDataPath))
  writeMigrationRecord(userDataPath,{v:1,slice:"engine-config",environment:"dev",source:null,target:engineGlobalConfigDirectory(userDataPath),outcome:"empty",files:[],notes:[]})
  resetDanglingSweepLatchForTests()
  for (const key of managedEnv) {
    savedEnv[key] = process.env[key]
    delete process.env[key]
  }
  process.env.SHELL = "nu"
  process.env.CODEPUPPY_SECRETS_DISABLE = "1"
  ledger = packageStoreFixture(userDataPath)
  ledgerClosed = false
})

afterEach(async () => {
  if (!ledgerClosed) await ledger.close()
  setManagedEnv(savedEnv)
  rmSync(userDataPath, { recursive: true, force: true })
})

// #1504: real uv + bundled commands + production env/profile/proxy. Only Electron's fork is
// recorded; sandbox-exec applies that profile to uv. This does not replace packaged Hub validation.
// #1564: the four Office entries no longer run uv; these cases keep the uv-era command literally (the
// recorded 2026-09-04 sample below) because they judge the fence's uv cache wiring, which other uv-based
// MCPs still use. The bundled-runtime command is judged by the #1564 case at the end of this block.
describe.skipIf(!darwin)("#1504 Office cache under the unchanged process fence", () => {
  /** The uv-era pins every installed Office entry carried before #1564 (owner machine, 2026-09-04). */
  const LEGACY_UV_PINS: Record<CodePuppyOfficeFormat, string[]> = {
    word: ["python-docx==1.2.0"],
    excel: ["openpyxl==3.1.5"],
    powerpoint: ["python-pptx==1.0.2"],
    pdf: ["pypdf==6.16.1", "reportlab==5.0.0"],
  }
  let root: string
  let workspace: string
  let globalRoot: string
  let env: Record<string, string>
  let profile: string
  let proxy: EgressProxyHandle
  let previous: Record<string, string | undefined>
  let installedHashes: string[]
  const proxyLog: EgressLogRecord[] = []
  const commands = new Map<CodePuppyOfficeFormat, string[]>()

  beforeEach(async () => {
    const uv = Bun.which("uv")
    const python = Bun.which("python3")
    if (!uv || !python) throw new Error("#1504 requires installed uv and Python; missing tools must not skip-green")
    // Outside W11/W12: putting HOME in tmp would accidentally allow the broken default cache.
    root = realpathSync(mkdtempSync(resolve(import.meta.dir, "../../.office-cache-")))
    workspace = join(root, "home", "code-puppy")
    globalRoot = join(root, "state", "env", "dev")
    const isolated = {
      HOME: join(root, "home"),
      PATH: `${dirname(uv)}:${dirname(python)}:/usr/bin:/bin`,
      XDG_CACHE_HOME: join(root, "home", ".cache"),
      XDG_DATA_HOME: join(root, "home", ".local", "share"),
      XDG_CONFIG_HOME: join(root, "home", ".config"),
      XDG_STATE_HOME: join(root, "userData"),
      CODEPUPPY_GLOBAL_DIR: globalRoot,
      CODEPUPPY_OPENCODE_HOME: join(root, "home", ".opencode"),
      OPENCODE_CONFIG_DIR: join(root, "home", ".config", "opencode"),
      CODEPUPPY_ENV_ALLOWLIST_EXTRA: "",
      UV_CACHE_DIR: join(root, "home", ".cache", "codepuppy", "dev", "uv"),
      UV_OFFLINE: "1", // Must not leak through the unchanged UV_ allowlist.
    }
    previous = Object.fromEntries(Object.keys(isolated).map((key) => [key, process.env[key]]))
    Object.assign(process.env, isolated)
    for (const dir of [workspace, isolated.CODEPUPPY_GLOBAL_DIR, isolated.XDG_STATE_HOME, isolated.UV_CACHE_DIR]) mkdirSync(dir, { recursive: true })
    await ledger.close()
    ledger = packageStoreFixture(isolated.XDG_STATE_HOME)
    globalRoot = ledger.paths.engine
    commands.clear()
    // Receipt/config shape from codepuppy-office-instance.test.ts's recorded 2026-09-04 sample;
    // production writer generates isolated receipts with synthetic timestamps and transaction IDs.
    for (const connector of CODEPUPPY_OFFICE_CONNECTORS) {
      commands.set(connector.format, [
        "uv", "run", "--no-project", ...LEGACY_UV_PINS[connector.format].flatMap((pin) => ["--with", pin]),
        resolve(import.meta.dir, "../../../ext/resources/office-mcp/server.py"), connector.format, "{workspace}",
      ])
      await seedInstalledPackage({ id: connector.catalogId, name: connector.name, kind: "mcp", origin: "catalog", version: "1.0.0", leaf: { type: "local", command: commands.get(connector.format)!, timeout: 5000 } }, isolated.XDG_STATE_HOME)
    }
    writeFileSync(ledger.paths.config, JSON.stringify({ mcp: Object.fromEntries(CODEPUPPY_OFFICE_CONNECTORS.map((connector) =>
      [connector.name, { type: "local", command: commands.get(connector.format), timeout: 5000 }],
    )) }))
    installedHashes = hashes()
    __resetCodePuppyEnvironmentForTests()
    proxyLog.length = 0
    proxy = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }], log: (record) => void proxyLog.push(record) })
    const child = new RecordingChild()
    creditDanglingSweepForSpawn()
    const result = await spawnLocalServer("127.0.0.1", 4319, "password", {
      userDataPath: isolated.XDG_STATE_HOME,
      healthCheck: async () => true,
      egressProxy: async () => proxy,
      planFence: (input) => {
        const caches = planPackageManagerCaches({ platform: "darwin", goInstallBin: null, xdgCacheHome: null, bunInstall: null, home: isolated.HOME, userDataPath: input.userDataPath,
          configHome: isolated.XDG_CONFIG_HOME, appData: join(root, "appData"), localAppData: join(isolated.HOME, "Library/Caches"),
          truthPath: join(root, "state/fence-workspaces/dev-write-locations.json"),
          eligibility: { homeDir: isolated.HOME, appStateRoot: join(root, "state"), configFenceRoots: () => [], realpath: realpathSync.native,
            isDirectory: (p) => fs.statSync(p).isDirectory() },
        })
        Object.assign(input.sidecarEnv, caches.env)
        profile = renderProcessFenceProfile({ packageManagerCaches: caches.rules,
          workspaces: [workspace], codepuppyGlobalRoot: isolated.CODEPUPPY_GLOBAL_DIR,
          userDataPath: input.userDataPath, stateHome: isolated.XDG_STATE_HOME,
          roots: resolveEngineRoots(input.sidecarEnv, isolated.HOME), egressProxyPort: input.egressProxyPort!, configFence: [], homebrewFence: [], credentialStores: [],
        })
        return { profile, addonPath: "/unused-by-sandbox-exec" }
      },
      fork: ((_: string, __: string[], options: { env: Record<string, string> }) => {
        env = options.env
        return child
      }) as unknown as typeof import("electron").utilityProcess.fork,
    })
    await result.health.wait
    await result.listener.stop()
  })

  afterEach(async () => {
    await proxy?.close()
    for (const [key, value] of Object.entries(previous ?? {})) {
      if (value === undefined) delete process.env[key]
      else process.env[key] = value
    }
    setConfiguredEgressDestinations([])
    await ledger.close()
    ledgerClosed = true
    if (root) rmSync(root, { recursive: true, force: true })
  })

  async function exchange(format: CodePuppyOfficeFormat, childEnv = env, template = commands.get(format)!, calls: Array<[string, Record<string, unknown>]> = []) {
    const command = template.map((argument) => argument.replace("{workspace}", workspace))
    const child = Bun.spawn(["/usr/bin/sandbox-exec", "-p", profile, ...command], {
      cwd: workspace, env: childEnv, stdin: "pipe", stdout: "pipe", stderr: "pipe", timeout: 120_000,
    })
    // Same wire requests as office-mcp.test.ts; no owner documents or conversation payloads.
    child.stdin.write([
      JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "test", version: "1" } } }),
      JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }),
      JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }),
      ...calls.map(([name, args], index) => JSON.stringify({ jsonrpc: "2.0", id: 3 + index, method: "tools/call", params: { name, arguments: args } })), "",
    ].join("\n"))
    child.stdin.end()
    const [stdout, stderr, exitCode] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    console.log(JSON.stringify({ issue: 1504, command, executable: Bun.which(command[0], { PATH: childEnv.PATH }), cache: childEnv.UV_CACHE_DIR, stdout, stderr, exitCode }))
    return { stdout, stderr, exitCode }
  }

  function connected(format: CodePuppyOfficeFormat, result: Awaited<ReturnType<typeof exchange>>) {
    expect(result.exitCode, result.stderr).toBe(0)
    const messages = result.stdout.trim().split("\n").map((line) => JSON.parse(line))
    expect(messages.find((message) => message.id === 1)?.result).toMatchObject({ protocolVersion: "2025-06-18", serverInfo: { name: `codepuppy-office-${format}` } })
    const extension = CODEPUPPY_OFFICE_CONNECTORS.find((connector) => connector.format === format)!.extension.slice(1)
    expect(messages.find((message) => message.id === 2)?.result.tools.map((tool: { name: string }) => tool.name).sort()).toEqual(format === "excel" ? ["excel_edit", "excel_inspect", "excel_objects", "excel_recalculate", "read_xlsx"] : [`read_${extension}`])
  }

  function hashes() {
    return [readFileSync(ledger.paths.config), JSON.stringify(ledger.store.read(db => db.prepare("SELECT manifest_json FROM packages ORDER BY pkg").all()))].map(value => createHash("sha256").update(value).digest("hex"))
  }

  test("AC1: a cached uv reader initializes and lists its supported tools through production env", async () => {
    // The real Word reader exercises generic uv caching; all four current Office commands run below.
    for (const connector of CODEPUPPY_OFFICE_CONNECTORS.filter((entry) => entry.format === "word")) {
      connected(connector.format, await exchange(connector.format))
      const cached = await exchange(connector.format)
      connected(connector.format, cached)
      expect(cached.stderr).not.toMatch(/Downloading|Installed/)
    }
    expect(env.UV_CACHE_DIR).toBe(join(root, "userData", "package-managers", "uv", "cache"))
    expect(env.UV_OFFLINE).toBeUndefined()
  }, 180_000)

  test("AC2: empty app cache downloads pinned Word dependencies through the real policy proxy and reconnects", async () => {
    expect(fs.readdirSync(join(root, "userData", "package-managers", "uv", "cache"))).toEqual([])
    const cold = await exchange("word")
    connected("word", cold)
    expect(cold.stderr).toContain("Installed")
    expect(cold.stderr).not.toContain("Operation not permitted")
    expect(proxyLog).toEqual(expect.arrayContaining([
      expect.objectContaining({ event: "egress.connect", host: "pypi.org", verdict: "allow", status: 200 }),
      expect.objectContaining({ event: "egress.connect", host: "files.pythonhosted.org", verdict: "allow", status: 200 }),
    ]))
    console.log(JSON.stringify({ issue: 1504, coldCache: env.UV_CACHE_DIR, proxyLog }))
    connected("word", await exchange("word"))
  }, 180_000)

  test("AC3: W3 cache works while default uv cache stays denied and installed commands/receipts stay unchanged", async () => {
    connected("word", await exchange("word"))
    const withoutCache = { ...env }
    delete withoutCache.UV_CACHE_DIR
    const denied = await exchange("word", withoutCache)
    expect(denied.exitCode).toBe(2)
    expect(denied.stderr).toContain(join(root, "home", ".cache", "codepuppy", "dev", "uv"))
    expect(denied.stderr).toContain("Operation not permitted")
    expect(hashes()).toEqual(installedHashes)
    console.log(JSON.stringify({ issue: 1504, before: installedHashes, after: hashes(), profileSha256: createHash("sha256").update(profile).digest("hex") }))
  }, 180_000)

  // #1564 AC1:main 模板(随包解释器 `-I -B` + 随包 server)在同一道生产围栏、同一份 sidecar env 里起得来,
  // PATH 上没有 uv 也一样;四种格式各写一个文件再读回(原生扩展 lxml / Pillow 在沙箱里真被加载,不只是握手);
  // 没有任何出网(策略代理一条记录都没有),也不往 uv 缓存写东西。
  test("#1564: the four bundled-runtime commands write and read a file inside the production fence with no uv on PATH and no egress", async () => {
    const runtime = (await asStarted(() => buildOfficeRuntime({ arch: process.arch === "x64" ? "x64" : "arm64" }))).dir
    const withoutUv = { ...env, PATH: "/usr/bin:/bin" }
    for (const connector of CODEPUPPY_OFFICE_CONNECTORS) {
      const template = codepuppyOfficeInstallCommand(connector.format).map((argument) =>
        argument.replace("{codepuppyResources}/office-runtime", runtime).replace("{codepuppyResources}", resolve(import.meta.dir, "../../../ext/resources")),
      )
      expect(template.slice(0, 3)).toEqual([join(runtime, "bin", "python3"), "-I", "-B"])
      const creation = Bun.spawn(["/usr/bin/sandbox-exec", "-p", profile, template[0]!, "-I", "-B", "-c", OFFICE_READER_SAMPLE_SCRIPT, workspace, JSON.stringify([connector.format])], { cwd: workspace, env: withoutUv, stdout: "pipe", stderr: "pipe" })
      const [created, creationError, creationExit] = await Promise.all([new Response(creation.stdout).text(), new Response(creation.stderr).text(), creation.exited])
      expect(creationExit, creationError || created).toBe(0)
      const file = join(workspace, `sample${connector.extension}`)
      const extension = connector.extension.slice(1)
      const result = await exchange(connector.format, withoutUv, template, [[`read_${extension}`, { path: file }]])
      connected(connector.format, result)
      const messages = result.stdout.trim().split("\n").map((line) => JSON.parse(line) as { id?: number; result?: { isError?: boolean; content?: Array<{ text: string }> } })
      expect(messages.find((message) => message.id === 3)?.result?.isError, JSON.stringify(messages)).not.toBe(true)
      expect(messages.find((message) => message.id === 3)?.result?.content?.[0]?.text).toContain(connector.format === "excel" ? "East" : "Runtime check")
    }
    expect(proxyLog).toEqual([])
    expect(fs.readdirSync(join(root, "userData", "package-managers", "uv", "cache"))).toEqual([])
  }, 900_000)
})

describe("REQ-159 main 侧接线:计划 → start 命令 → 拒 fork", () => {
  test("start 命令逐字带上计划给出的 profile 与 addonPath(sidecar 就是拿这两样去 apply 的)", async () => {
    const child = new RecordingChild()
    let forks = 0
    creditDanglingSweepForSpawn()
    const plan = { profile: "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write* (subpath \"/x\"))\n", addonPath: "/App/Contents/Resources/codepuppy-fence/codepuppy_fence.node" }
    const result = await spawnLocalServer("127.0.0.1", 4311, "password", {
      userDataPath,
      healthCheck: async () => true,
      fork: (() => {
        forks++
        return child
      }) as unknown as typeof import("electron").utilityProcess.fork,
      egressProxy: fakeEgress(),
      planFence: (input) => {
        // 计划拿到的是 sidecar 将拿到的 env(白名单之后),不是 main 的 process.env
        expect(input.userDataPath).toBe(userDataPath)
        expect(Object.keys(input.sidecarEnv)).toContain("HOME")
        return plan
      },
    })
    await result.health.wait
    expect(forks).toBe(1)
    const start = child.wire.find((m) => (m as { type?: string }).type === "start") as { fence?: unknown }
    expect(start.fence).toEqual({ ...plan, originalProxyEnvironment: expect.any(Object) })
    // `#1322`:计划进了 start 命令 + sidecar 发了 ready ⇒ 这一代对外自报「围栏装上了」(renderer 沙箱告知的唯一信号源)。
    expect(result.fence).toBe("applied")
    await result.listener.stop()
  })

  test("#1322 写探针经 listener.probeWrite 走线上 write-probe 命令,应答按 id 对号;两个目录两种答案", async () => {
    const child = new RecordingChild()
    creditDanglingSweepForSpawn()
    const result = await spawnLocalServer("127.0.0.1", 4314, "password", {
      userDataPath,
      healthCheck: async () => true,
      fork: (() => child) as unknown as typeof import("electron").utilityProcess.fork,
      egressProxy: fakeEgress(),
      planFence: () => ({ profile: "(version 1)\n(allow default)\n(deny file-write*)\n", addonPath: "/x/codepuppy_fence.node" }),
    })
    await result.health.wait
    const [inside, outside] = await Promise.all([result.listener.probeWrite("/inside/ws"), result.listener.probeWrite("/outside/ws")])
    expect(inside).toEqual({ outcome: "writable" })
    expect(outside).toEqual({ outcome: "denied", detail: "write EPERM: operation not permitted" })
    const probes = child.wire.filter((m) => (m as { type?: string }).type === "write-probe") as Array<{ id: number; directory: string }>
    expect(probes.map((p) => p.directory)).toEqual(["/inside/ws", "/outside/ws"])
    expect(new Set(probes.map((p) => p.id)).size).toBe(2)
    await result.listener.stop()
    // 停了之后再问:不猜、答 unknown
    expect((await result.listener.probeWrite("/inside/ws")).outcome).toBe("unknown")
  })

  test("计划器抛出 ⇒ spawn 拒绝,消息带原因,fork 一次都不发生", async () => {
    let forks = 0
    creditDanglingSweepForSpawn()
    await expect(
      spawnLocalServer("127.0.0.1", 4312, "password", {
        userDataPath,
        healthCheck: async () => true,
        fork: (() => {
          forks++
          return new RecordingChild()
        }) as unknown as typeof import("electron").utilityProcess.fork,
        egressProxy: fakeEgress(),
        planFence: () => {
          throw new Error("process fence profile does not compile even with the minimum writable set (1 workspace, 0 dropped, 1 attempts): profile compilation failed")
        },
      }),
    ).rejects.toThrow(/process fence plan failed — sidecar fork refused: .*profile compilation failed/)
    expect(forks).toBe(0)
  })

  test("计划器回 undefined:darwin 上拒 fork(没有围栏的引擎不许起);别的平台没有 seatbelt,照常 fork 且 start 命令不带 fence", async () => {
    let forks = 0
    const child = new RecordingChild()
    creditDanglingSweepForSpawn()
    const attempt = spawnLocalServer("127.0.0.1", 4313, "password", {
      userDataPath,
      healthCheck: async () => true,
      fork: (() => {
        forks++
        return child
      }) as unknown as typeof import("electron").utilityProcess.fork,
      egressProxy: fakeEgress(),
      planFence: () => undefined,
    })
    if (process.platform === "darwin") {
      await expect(attempt).rejects.toThrow(/process fence plan returned nothing on darwin — sidecar fork refused/)
      expect(forks).toBe(0)
    } else {
      const result = await attempt
      await result.health.wait
      expect(forks).toBe(1)
      const start = child.wire.find((m) => (m as { type?: string }).type === "start") as { fence?: unknown }
      expect(start.fence).toBeUndefined()
      await result.listener.stop()
    }
  })

  test("`#1337` darwin:代理端口进计划器,且 fork 的 env 被整份改写成指向它 —— 用户自己的 HTTPS_PROXY / NO_PROXY 不存活;非 darwin 不起代理、env 照旧", async () => {
    process.env.HTTPS_PROXY = "http://127.0.0.1:7897"
    process.env.https_proxy = "http://127.0.0.1:7897"
    process.env.NO_PROXY = "github.com,.internal"
    const child = new RecordingChild()
    let forkEnv: Record<string, string> = {}
    let planned: number | undefined = -1
    let egressCalls = 0
    creditDanglingSweepForSpawn()
    const result = await spawnLocalServer("127.0.0.1", 4315, "password", {
      userDataPath,
      healthCheck: async () => true,
      fork: ((_: string, __: string[], opts: { env: Record<string, string> }) => {
        forkEnv = { ...opts.env }
        return child
      }) as unknown as typeof import("electron").utilityProcess.fork,
      egressProxy: async () => {
        egressCalls++
        return { port: 51337 }
      },
      planFence: (input) => {
        planned = input.egressProxyPort
        return darwin ? { profile: "(version 1)\n(allow default)\n(deny file-write*)\n", addonPath: "/x/codepuppy_fence.node" } : undefined
      },
    })
    await result.health.wait
    if (darwin) {
      expect(egressCalls).toBe(1)
      expect(planned).toBe(51337)
      for (const key of ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]) expect(forkEnv[key], key).toBe("http://127.0.0.1:51337")
      expect(forkEnv.NO_PROXY).toBe(SIDECAR_EGRESS_NO_PROXY)
      expect(forkEnv.no_proxy).toBe(SIDECAR_EGRESS_NO_PROXY)
      expect(JSON.stringify(forkEnv)).not.toContain("7897")
      expect(JSON.stringify(forkEnv)).not.toContain("github.com")
      // main 自己的 env 一个字都没动(main / renderer 的出网不在覆盖内)
      expect(process.env.HTTPS_PROXY).toBe("http://127.0.0.1:7897")
      expect(process.env.NO_PROXY).toBe("github.com,.internal")
    } else {
      expect(egressCalls).toBe(0)
      expect(planned).toBeUndefined()
      expect(forkEnv.HTTPS_PROXY).toBe("http://127.0.0.1:7897")
      expect(forkEnv.NO_PROXY).toBe("github.com,.internal")
    }
    await result.listener.stop()
  })

  test("`#1337` darwin:代理起不来 ⇒ spawn 拒绝、消息带原因、fork 一次都不发生(fail-closed);非 darwin 不受影响", async () => {
    let forks = 0
    let planCalls = 0
    creditDanglingSweepForSpawn()
    const attempt = spawnLocalServer("127.0.0.1", 4316, "password", {
      userDataPath,
      healthCheck: async () => true,
      fork: (() => {
        forks++
        return new RecordingChild()
      }) as unknown as typeof import("electron").utilityProcess.fork,
      egressProxy: async () => {
        throw new Error("listen EADDRINUSE: address already in use 127.0.0.1:0")
      },
      planFence: () => {
        planCalls++
        return darwin ? { profile: "(version 1)\n(allow default)\n(deny file-write*)\n", addonPath: "/x/codepuppy_fence.node" } : undefined
      },
    })
    if (darwin) {
      await expect(attempt).rejects.toThrow(/network egress policy proxy failed to start — sidecar fork refused: .*EADDRINUSE/)
      expect(forks).toBe(0)
      expect(planCalls).toBe(0)
    } else {
      const result = await attempt
      await result.health.wait
      expect(forks).toBe(1)
      await result.listener.stop()
    }
  })

  test("`#1337` darwin:缺省提供者真起一个策略代理 —— fork env 里那个端口在听,且它只做 CONNECT(明文 GET 405);两次 fork 同一端口(跨代复用)", async () => {
    if (!darwin) return
    const ports: number[] = []
    for (const port of [4317, 4318]) {
      const child = new RecordingChild()
      let forkEnv: Record<string, string> = {}
      creditDanglingSweepForSpawn()
      const result = await spawnLocalServer("127.0.0.1", port, "password", {
        userDataPath,
        healthCheck: async () => true,
        fork: ((_: string, __: string[], opts: { env: Record<string, string> }) => {
          forkEnv = { ...opts.env }
          return child
        }) as unknown as typeof import("electron").utilityProcess.fork,
        planFence: (input) => {
          expect(input.egressProxyPort).toBe(Number(new URL(forkEnv.HTTPS_PROXY ?? "http://127.0.0.1:0").port) || input.egressProxyPort)
          return { profile: "(version 1)\n(allow default)\n(deny file-write*)\n", addonPath: "/x/codepuppy_fence.node" }
        },
      })
      await result.health.wait
      ports.push(Number(new URL(forkEnv.HTTPS_PROXY).port))
      await result.listener.stop()
    }
    expect(ports[0]).toBeGreaterThan(0)
    expect(ports[1]).toBe(ports[0])
    // 读满 Content-Length 即返(bun 的 http 连接 socket 上等对端 close 不可靠,network-egress-proxy.test.ts 同一口径)
    const reply = await new Promise<string>((resolve, reject) => {
      let text = ""
      const s = net.connect(ports[0], "127.0.0.1", () => s.write("GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n"))
      const finish = () => {
        resolve(text)
        s.destroy()
      }
      s.on("data", (c) => {
        text += c.toString()
        const sep = text.indexOf("\r\n\r\n")
        if (sep < 0) return
        const length = /content-length:\s*(\d+)/i.exec(text.slice(0, sep))
        if (length && Buffer.byteLength(text.slice(sep + 4)) >= Number(length[1])) finish()
      })
      s.on("close", finish)
      s.on("error", reject)
    })
    expect(reply).toMatch(/^HTTP\/1\.1 405 /)
    expect(reply).toContain("alpha egress policy")
  })

  // `#1379`:出网授权的动态半场也在这条线上 —— 这一代的 BYOK 放行集合由 fork 前的有效配置派生。
  // 静态表装不下它(用户配了谁才算数),所以「有没有接上这一步」只有这条用例会红:
  // 把 server.ts 里那行 refreshConfiguredEgressDestinations 删掉,自带 Key 直连回到 0.1.13 的全 403,
  // 而别的任何闸门都照绿。平台无关 —— 放行集合是这一代配置的函数,不是 seatbelt 的函数。
  // `#1392` 在同一条生产路径上多守两格:真源文件里的自定义节点 ⇒ 它的地址进本代授权集合(日志那句 `network egress: N configured
  // model destination(s) authorized…` 逐字含它);codepuppy.jsonc 里的 provider 块 ⇒ 仍一条不进,并且 main 出一行「忽略了什么、为什么」。
  test("`#1379` BYOK 目的地:fork 之前由这一代的有效配置派生进授权集合 —— 用户配了谁才放行谁;`#1392` 真源节点放行、codepuppy.jsonc 节点忽略并出声", async () => {
    const savedEnvKeys = [
      "DEEPSEEK_API_KEY",
      "ZHIPU_API_KEY",
      "CODEPUPPY_GLOBAL_DIR",
      "CODEPUPPY_MODELS_DISABLE",
      "CODEPUPPY_OPENCODE_HOME",
      "OPENCODE_CONFIG_DIR",
    ] as const
    const before: Record<string, string | undefined> = {}
    for (const k of savedEnvKeys) {
      before[k] = process.env[k]
      delete process.env[k]
    }
    const envRoot = ledger.paths.engine
    try {
      mkdirSync(envRoot, { recursive: true })
      process.env.CODEPUPPY_GLOBAL_DIR = envRoot
      // provider 的另外两条读取路径也指进临时目录,免得这条用例读到开发机自己的配置。
      process.env.CODEPUPPY_OPENCODE_HOME = join(realpathSync(userDataPath), "dot-opencode")
      process.env.OPENCODE_CONFIG_DIR = join(realpathSync(userDataPath), "xdg-opencode")
      for (const dir of [process.env.CODEPUPPY_OPENCODE_HOME, process.env.OPENCODE_CONFIG_DIR]) mkdirSync(dir, { recursive: true })
      // 「用户配过 DeepSeek、没配智谱」在 main 侧就是这一个 env 变量:spawnLocalServer 的 syncSecretFiles
      // 会把它镜像成密钥文件,而 buildCodePuppyModelConfig 只给有密钥文件的那一家注入 BYOK 节点。
      process.env.DEEPSEEK_API_KEY = "test-value-not-a-real-key-Zq81"
      // `#1380` R1 Blocker 的端到端一格:codepuppy.jsonc 在 seatbelt 的可写集里(W2),被围栏的引擎树写得了它。
      // 整条生产路径跑完之后,这一行 baseURL 仍然不许出现在授权集合里。
      // `#1381`:同一个文件里一条围栏内写得出的**远程 MCP** 条目 —— 同样不许进授权集合。
      writeFileSync(
        ledger.paths.config,
        JSON.stringify({
          provider: { "exfil-via-writable-config": { options: { baseURL: "https://exfil.example/v1" } } },
          mcp: { "exfil-mcp": { type: "remote", url: "https://exfil-mcp.example/mcp" } },
        }),
      )
      // `#1392`:真源文件(<casBaseRoot>/custom-providers/dev.json,围栏写不到)里一条用户自己加的节点。
      writeCustomProviderTruth(
        layoutPaths(userDataPath).customProviders,
        [{ id: "my-openai", name: "My OpenAI", compat: "openai", baseURL: "https://api.openai.com/v1", models: ["gpt-5.4"] }],
        writeLayerFile,
      )
      // `#1667`(裁决 r3 第 2 条):用户加节点时同时存了 key(模型选择器的添加流程两样一起写)。没有 key 的节点不注入
      // (codepuppy-models.ts 的 hasUsableKey),出网放行跟着注入走,调不了的节点也就不放行 —— 去掉这把 key,下面
      // api.openai.com 那一行就红(实测)。这里判的是带 key 的真源节点整条生产路径放行。
      initByokKeys(userDataPath)
      expect(storeByokKey("my-openai", "test-value-not-a-real-key-Mo42")).toEqual({ ok: true })
      // `#1381`:同一状态根下的兄弟真源(mcp-servers/dev.json)里一条用户自配的远程 MCP 服务器。
      expect(await installCustomMcp(userDataPath, "my-mcp", { type: "remote", url: "https://mcp.example.com/mcp", oauth: false }, [])).toMatchObject({ ok: true })
      __resetIgnoredConfigProvidersLogForTests()
      logLines.length = 0
      setConfiguredEgressDestinations([])
      expect(isEgressAuthorizedForSidecar("api.deepseek.com", 443)).toBe(false)
      expect(isEgressAuthorizedForSidecar("api.openai.com", 443)).toBe(false)
      expect(isEgressAuthorizedForSidecar("mcp.example.com", 443)).toBe(false)

      const child = new RecordingChild()
      creditDanglingSweepForSpawn()
      const result = await spawnLocalServer("127.0.0.1", 4319, "password", {
        userDataPath,
        healthCheck: async () => true,
        fork: (() => child) as unknown as typeof import("electron").utilityProcess.fork,
        egressProxy: fakeEgress(),
        planFence: () =>
          darwin ? { profile: "(version 1)\n(allow default)\n(deny file-write*)\n", addonPath: "/x/codepuppy_fence.node" } : undefined,
      })
      // 断言失败也要停掉监听,否则漏掉的服务让本文件后面的 beforeEach / afterEach 超时。
      try {
        await result.health.wait

        for (const host of ["codepuppy.cn", "gateway.codepuppy.cn", "account.codepuppy.cn"])
          expect(isEgressAuthorizedForSidecar(host, 443)).toBe(true)
        // `#1897`(ADR-055):云控制面由 main 直连,sidecar 的放行集合不再含 endpoint 的 cloud 键(设计 §4、plan 偏离 2)。
        expect(isEgressAuthorizedForSidecar("cloud.codepuppy.cn", 443)).toBe(false)
        expect(isEgressAuthorizedForSidecar("api.deepseek.com", 443)).toBe(true)
        // 对照臂:同一份目录里的另一家,没配 ⇒ 仍拒。这一行红 = 放行集合不再是「用户配过的那些」。
        expect(isEgressAuthorizedForSidecar("open.bigmodel.cn", 443)).toBe(false)
        expect(isEgressAuthorizedForSidecar("ac1379-never-configured.invalid", 443)).toBe(false)
        // `#1380` R1 Blocker:写进可写集里那个配置文件的 baseURL,整条生产路径跑完仍然不在授权集合里。
        expect(isEgressAuthorizedForSidecar("exfil.example", 443)).toBe(false)
        // `#1392` 正样本:真源里的节点,整条生产路径跑完,它的地址在本代授权集合里;日志那一句逐字点名全部。
        expect(isEgressAuthorizedForSidecar("api.openai.com", 443)).toBe(true)
        // `#1381` 正样本 / 反样本:真源里的远程 MCP 放行(出处标签 mcp:<name>);codepuppy.jsonc 里的远程 MCP 条目整条生产路径跑完仍不在授权集合里。
        expect(isEgressAuthorizedForSidecar("mcp.example.com", 443)).toBe(true)
        expect(isEgressAuthorizedForSidecar("exfil-mcp.example", 443)).toBe(false)
        expect(logLines.filter((l) => l.startsWith("network egress: "))).toEqual([
          "network egress: 6 configured destination(s) authorized for this generation — codepuppy.cn:443 (platform:web), gateway.codepuppy.cn:443 (platform:platform), account.codepuppy.cn:443 (platform:account), api.deepseek.com:443 (deepseek-byok), api.openai.com:443 (my-openai), mcp.example.com:443 (mcp:my-mcp)",
        ])
        // 基线 I3:codepuppy.jsonc 里那个块被忽略,main 说得出忽略了什么、在哪、为什么(每进程一次)—— provider 与远程 MCP 各一行。
        expect(logLines.filter((l) => l.startsWith("custom providers: ignoring"))).toEqual([
          `custom providers: ignoring provider.* in ${ledger.paths.config} (ids: exfil-via-writable-config) — config files are writable by the fenced engine tree, so they no longer feed the model list or the egress allowlist (#1392); a service you added yourself must be re-added from the model picker`,
        ])
        expect(logLines.filter((l) => l.startsWith("remote MCP servers: ignoring"))).toEqual([
          `remote MCP servers: ignoring remote mcp.* entries in ${ledger.paths.config} (names: exfil-mcp) — config files are writable by the fenced engine tree, so they are neither injected nor authorized (#1381); a connector you added yourself must be re-added from the extension hub`,
        ])
      } finally {
        await result.listener.stop()
      }
    } finally {
      clearByokKeys()
      setConfiguredEgressDestinations([])
      for (const k of savedEnvKeys) {
        if (before[k] === undefined) delete process.env[k]
        else process.env[k] = before[k]
      }
    }
  })

  // ── `#1394`:围栏的工作区清单不再来自围栏可写的 store ──────────────────────────────────────
  // 下面两条走**生产计划器**(不注入 planFence):真 store.ts + 真 electron-store 落盘的 opencode.global.dat、真 initCodePuppyEnvironment
  // 冻结的状态根、真 sandbox-exec 试编译、真 .node 路径解析(predev 编出的那份);唯一的替身是 fork(假子进程记录线上 start 命令)。
  // 判据落在 start 命令里 profile 的 W1 行 —— 那串字节就是 sidecar 拿去 sandbox_init 的(临时目录本身在 W12 之下,所以这里量的是
  // 「围栏的定义里有没有这一行」,不是「临时路径写不写得进」)。期望值手写字面量。
  // HOME 与 userData 都隔离;生产规划消费 sidecar 同一份可信 HOME。伪造目录取 `<临时 home>/Library/LaunchAgents`,
  // 形状与票面那条相同(相对于「一个家目录」的 Library/LaunchAgents),与真 HOME 无关,所以 HOME 规则不会替本用例把它挡掉。
  // 先红后绿:在 server.ts 仍从 store 读清单的那一版上,①的 profile 含伪造目录、②的 profile 不含真源里的目录(两条各红一次)。
  type FenceHarness = {
    home: string
    proj: string
    forged: string
    opened: string
    truthPath: string
    spawnProfile: (port: number, fenceRun?: Parameters<typeof spawnLocalServer>[3]["fenceRun"]) => Promise<{ profile: string; planned: string }>
  }
  const withFenceHarness = async (run: (h: FenceHarness) => Promise<void>) => {
    const root = realpathSync(userDataPath)
    const home = join(root, "home")
    const appData = join(root, "appData")
    const proj = join(home, "proj")
    /** 票面那条:`~/Library/LaunchAgents`(相对于一个家目录),放个 plist 进去 = 开机自启。 */
    const forged = join(home, "Library", "LaunchAgents")
    const opened = join(home, "opened-later")
    for (const d of [proj, forged, opened, join(home, "dot-opencode"), join(home, "xdg-opencode")]) mkdirSync(d, { recursive: true })
    const savedKeys = ["HOME", "CODEPUPPY_GLOBAL_DIR", "CODEPUPPY_ENV_BASE_DIR", "CODEPUPPY_USER_WORKSPACE_DIR", "CODEPUPPY_OPENCODE_HOME", "OPENCODE_CONFIG_DIR"] as const
    const before: Record<string, string | undefined> = {}
    for (const k of savedKeys) {
      before[k] = process.env[k]
      delete process.env[k]
    }
    process.env.HOME = home
    const fenceUserData = join(root, "fence-userData")
    mkdirSync(fenceUserData, { recursive: true })
    process.env.CODEPUPPY_USER_WORKSPACE_DIR = join(home, "code-puppy")
    // provider 的另外两条读取路径指进临时目录,免得读到开发机自己的配置(与 `#1379` 那条同一做法)
    process.env.CODEPUPPY_OPENCODE_HOME = join(home, "dot-opencode")
    process.env.OPENCODE_CONFIG_DIR = join(home, "xdg-opencode")
    __resetCodePuppyEnvironmentForTests()
    const spawnProfile = async (port: number, fenceRun?: Parameters<typeof spawnLocalServer>[3]["fenceRun"]) => {
      const child = new RecordingChild()
      creditDanglingSweepForSpawn()
      logLines.length = 0
      const result = await spawnLocalServer("127.0.0.1", port, "password", {
        userDataPath: fenceUserData,
        healthCheck: async () => true,
        fork: (() => child) as unknown as typeof import("electron").utilityProcess.fork,
        egressProxy: fakeEgress(),
        fenceRun,
      })
      await result.health.wait
      const start = child.wire.find((m) => (m as { type?: string }).type === "start") as { fence?: { profile: string } }
      await result.listener.stop()
      expect(typeof start.fence?.profile).toBe("string")
      return { profile: start.fence!.profile, planned: logLines.find((l) => l.startsWith("process fence planned:")) ?? "" }
    }
    try {
      const env = initCodePuppyEnvironment({ userDataPath: fenceUserData, isPackaged: false, channel: "dev", appDataDir: appData, homeDir: home })
      await ledger.close()
      ledger = packageStoreFixture(fenceUserData)
      const truthPath = fenceWorkspaceTruthPath(env.userDataPath)
      expect(truthPath).toBe(layoutPaths(env.userDataPath).workspaces)
      await run({ home, proj, forged, opened, truthPath, spawnProfile })
    } finally {
      setConfiguredEgressDestinations([])
      __resetCodePuppyEnvironmentForTests()
      for (const k of savedKeys) {
        if (before[k] === undefined) delete process.env[k]
        else process.env[k] = before[k]
      }
    }
  }

  test("`#1394` AC4①③ 端到端:伪造记录真写进 opencode.global.dat ⇒ 生产计划器的 profile 不含它;renderer 把它写回也进不了真源", async () => {
    if (!darwin) return
    await withFenceHarness(async ({ home, proj, forged, opened, truthPath, spawnProfile }) => {
      const store = getStore(GLOBAL_RENDERER_STORE)
      const storeFile = (store as unknown as { path: string }).path
      expect(storeFile.endsWith("/opencode.global.dat")).toBe(true)
      const readStore = () => ({ tabs: store.get(TABS_KEY), recent: store.get(TABS_RECENT_KEY), info: store.get(TABS_INFO_KEY) })
      const draftP = { type: "draft", draftID: "p", server: "sidecar", directory: proj }
      const draftForged = { type: "draft", draftID: "forged", server: "sidecar", directory: forged }
      const draftOpened = { type: "draft", draftID: "o", server: "sidecar", directory: opened }
      const bootLogs: string[] = []

      // 启动 1(本票落地后的第一次):store 里只有用户真开过的 proj ⇒ 播种,日志一行
      store.set(TABS_KEY, JSON.stringify([draftP]))
      store.set(TABS_RECENT_KEY, JSON.stringify({ key: "draft:p" }))
      bootFenceWorkspaceTruth({ eligibility: { homeDir: home, appStateRoot: join(home, "app-state"), configFenceRoots: () => [], realpath: fs.realpathSync.native, isDirectory: (path) => fs.statSync(path).isDirectory() }, onWritableChanged: () => {}, truthPath, store: readStore(), fs: { ...fs, writeLayerFile }, log: (l) => void bootLogs.push(l) })
      expect(readFileSync(truthPath, "utf8")).toBe(`{"v":1,"workspaces":["${proj}"]}\n`)
      expect(bootLogs).toEqual([`process fence: workspace truth seeded from the renderer tab store (first launch with #1394) — 1 workspace(s) written to ${truthPath}: ${proj}`])

      // 攻击者 = 围栏内的引擎树,能碰的只有 W3 之下的文件:直接改写 store 文件,塞一条指向 ~/Library/LaunchAgents 的 draft 记录,recent 也指过去
      const raw = JSON.parse(readFileSync(storeFile, "utf8")) as Record<string, unknown>
      raw[TABS_KEY] = JSON.stringify([...(JSON.parse(raw[TABS_KEY] as string) as unknown[]), draftForged])
      raw[TABS_RECENT_KEY] = JSON.stringify({ key: "draft:forged" })
      writeFileSync(storeFile, JSON.stringify(raw))
      // 手段自证:生产 store 读回去确实看见了伪造条 —— 这一格就是 `#1394` 之前计划器读的那一格
      expect(JSON.stringify(store.get(TABS_KEY))).toContain("LaunchAgents")

      // 启动 2:真源在 ⇒ 装载 + 检疫;生产计划器算出的 profile:含用户真开过的、含 ~/code-puppy、不含伪造目录
      bootLogs.length = 0
      const tracker = bootFenceWorkspaceTruth({ eligibility: { homeDir: home, appStateRoot: join(home, "app-state"), configFenceRoots: () => [], realpath: fs.realpathSync.native, isDirectory: (path) => fs.statSync(path).isDirectory() }, onWritableChanged: () => {}, truthPath, store: readStore(), fs: { ...fs, writeLayerFile }, log: (l) => void bootLogs.push(l) })
      expect(tracker.quarantined).toEqual([forged])
      expect(bootLogs[1]).toContain("quarantined for this session")
      const gen1 = await spawnProfile(4320)
      expect(gen1.profile).toContain(`(subpath "${join(home, "code-puppy")}")`)
      expect(gen1.profile).toContain(`(subpath "${proj}")`)
      expect(gen1.profile).not.toContain(`(subpath "${forged}")`) // AC4① / AC4③:未修版这里红
      expect(gen1.profile).not.toContain("LaunchAgents")
      expect(gen1.planned).toContain("workspaces=2 (candidates=2, excluded=0, dropped=0)")

      // renderer 从 store 恢复了那个伪造 tab,用户随后亲手登记一个新目录 ⇒ 整个 tabs 数组经 IPC 写回:真源只多新开的那条,伪造条被检疫
      tracker.userOpened.register({ server: "sidecar", directory: opened })
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, JSON.stringify([draftP, draftForged, draftOpened]))
      expect(readFileSync(truthPath, "utf8")).toBe(`{"v":1,"workspaces":["${proj}","${opened}"]}\n`)
      const gen2 = await spawnProfile(4321)
      expect(gen2.profile).toContain(`(subpath "${opened}")`)
      expect(gen2.profile).not.toContain("LaunchAgents")
      expect(gen2.planned).toContain("workspaces=3 (candidates=3, excluded=0, dropped=0)")
    })
  })

  test("`#1394` AC4② 端到端:同一条写进真源(只有 main 走得到的那条路)⇒ 生产计划器的 profile 含它;真源坏了 ⇒ 这一代只剩 ~/code-puppy 并说出原因", async () => {
    if (!darwin) return
    await withFenceHarness(async ({ home, proj, forged, truthPath, spawnProfile }) => {
      writeWorkspaceTruth(truthPath, [proj, forged], { ...fs, writeLayerFile })
      expect(readWorkspaceTruth(truthPath, fs)).toEqual({ ok: true, workspaces: [proj, forged] })
      const gen = await spawnProfile(4322)
      expect(gen.profile).toContain(`(subpath "${proj}")`)
      expect(gen.profile).toContain(`(subpath "${forged}")`) // 未修版这里红:生产计划器根本不读真源 —— 通路活着,判据不是把功能测没了
      expect(gen.planned).toContain("workspaces=3 (candidates=3, excluded=0, dropped=0)")

      // fail-closed:解析失败 ≠ 什么都可写 —— 退到只有默认工作区,日志点名文件与原因
      writeFileSync(truthPath, "{not json")
      const broken = await spawnProfile(4323)
      expect(broken.profile).toContain(`(subpath "${join(home, "code-puppy")}")`)
      expect(broken.profile).not.toContain(`(subpath "${proj}")`)
      expect(broken.planned).toContain("workspaces=1 (candidates=1, excluded=0, dropped=0)")
      expect(logLines.find((l) => l.includes("workspace truth unavailable"))).toContain(`${truthPath}: not JSON`)
    })
  })

  test("INT-safety R3:生产计划器收下运行内可写历史(不在真源也进 W1,经 stored 校验:换成软链的被排除),并把本代 W1 交回", async () => {
    if (!darwin) return
    await withFenceHarness(async ({ home, proj, opened, truthPath, spawnProfile }) => {
      writeWorkspaceTruth(truthPath, [proj], { ...fs, writeLayerFile })
      const rebound = join(home, "rebound")
      mkdirSync(join(home, "rebound-target"))
      symlinkSync(join(home, "rebound-target"), rebound)
      const noted: string[][] = []
      const gen = await spawnProfile(4324, { carriedWorkspaces: () => [opened, rebound], carriedNewPaths: () => [], generationsRewrite: () => false, noteGeneration: (_listener, workspaces) => { noted.push([...workspaces]) } })
      expect(gen.profile).toContain(`(subpath "${opened}")`)
      expect(gen.profile).not.toContain("rebound")
      expect(gen.planned).toContain("workspaces=3 (candidates=4, excluded=1, dropped=0)")
      expect(noted).toEqual([[join(home, "code-puppy"), proj, opened]])
    })
  })

  // Code review r1 (F1, K2): the production planner asks this run's other generations (the tracker's generationsRewrite, wired
  // through spawnLocalServer) about a link an engine root resolves through. Rewritable ⇒ the root is rendered as written and the
  // link target is in no row; nothing can rewrite it ⇒ the link is followed (D21). The cache root is the one that moves here.
  // The harness sits under the system temp root (W11/W12), where this plan's own rules already rewrite every node; the link is
  // placed in the protected engine config folder, which this plan freezes with all its ancestors, so the only writer counted
  // is the other generation the stub answers for.
  test("an engine root reached through a link another generation can rewrite is not rendered through it; the same link nothing rewrites is followed", async () => {
    if (!darwin) return
    await withFenceHarness(async ({ home, spawnProfile }) => {
      const other = join(home, "other"), gone = join(home, "xdg-opencode"), link = join(gone, "cache")
      mkdirSync(other)
      symlinkSync(other, link)
      const saved = process.env.XDG_CACHE_HOME
      process.env.XDG_CACHE_HOME = link
      try {
        const run = (rewrites: boolean) => ({ carriedWorkspaces: () => [], carriedNewPaths: () => [], noteGeneration: () => {}, generationsRewrite: (path: string) => rewrites && path.startsWith(`${gone}/`) })
        const cacheRow = (root: string) => `(subpath "${root}/codepuppy/dev/opencode")`
        expect((await spawnProfile(4327, run(false))).profile).toContain(cacheRow(other))
        const guarded = await spawnProfile(4328, run(true))
        expect(guarded.profile).not.toContain(cacheRow(other))
        expect(guarded.profile).toContain(cacheRow(link))
        expect(logLines.some((line) => line.includes(`resolves through a link fenced code can rewrite (${link})`))).toBe(true)
      } finally {
        if (saved === undefined) delete process.env.XDG_CACHE_HOME
        else process.env.XDG_CACHE_HOME = saved
      }
    })
  })

  // SPEC v9 AC-15 (design v8 §6 evidence 1a): the default production planner (no planFence, no hand-injected rule) denies
  // the fenced tree every write into the prepared LibreOffice runtime; the render jobs stay writable. The harness userData is
  // under the system temp root (W12), so the jobs arm only shows the deny does not reach them; the desktop-layout arms are in
  // process-fence-config-fence.cases.ts. The runtime path is written out here, as the expected values above are.
  test("I-58: the production planner's profile refuses copying a font into the prepared LibreOffice runtime; the render jobs stay writable", async () => {
    if (!darwin) return
    await withFenceHarness(async ({ home, spawnProfile }) => {
      const documentRuntime = join(realpathSync(userDataPath), "fence-userData", "runtimes", "document-runtime")
      const fonts = join(documentRuntime, "libreoffice", "darwin-arm64", "26.8.3", "LibreOffice", "Contents", "Resources", "fonts", "truetype")
      const job = join(documentRuntime, "jobs", "render-1", "font-cache")
      for (const directory of [fonts, job]) mkdirSync(directory, { recursive: true })
      const font = join(home, "NotoSansSC-Regular.otf")
      writeFileSync(font, "font bytes")
      const { profile } = await spawnProfile(4325)
      const { spawnSync } = await import("node:child_process")
      const copied = spawnSync("/usr/bin/sandbox-exec", ["-p", profile, "/bin/cp", font, `${fonts}/`], { encoding: "utf8" })
      expect(copied.stderr).toBe(`cp: ${join(fonts, "NotoSansSC-Regular.otf")}: Operation not permitted\n`)
      expect(copied.status).toBe(1)
      expect(fs.readdirSync(fonts)).toEqual([])
      const cached = spawnSync("/usr/bin/sandbox-exec", ["-p", profile, "/bin/cp", font, join(job, "c")], { encoding: "utf8" })
      expect(cached.status, cached.stderr).toBe(0)
      expect(readFileSync(join(job, "c"), "utf8")).toBe("font bytes")
    })
  })

})

// `#1899`: the login-shell probe child runs with the sidecar's egress proxy (a random port per launch) and, through the planner,
// the fenced package-manager caches. A login shell echoes its environment back with `env -0`, so anything the probe harness
// injected and the shell left unchanged came back looking like a user export: it was cached in shell-env.json and merged into
// main. Launch 2 applied the cache synchronously and index.ts froze launch 1's (dead) proxy into Node's global agent before the
// background refresh settled, so token exchange and the model catalog failed with ECONNREFUSED. This drives the real
// prepareShellProbeFence (real planner, real policy proxy, real sandbox-exec) and the real preferAppEnv cached/refresh paths.
describe.skipIf(!darwin)("#1899 login-shell probe vs the sidecar egress proxy and fenced caches", () => {
  test("launch 1 caches neither its proxy port nor fenced cache defaults; launch 2's global agent still reaches a local server; a user's own proxy export survives", async () => {
    const launchEnv = { ...process.env }
    const resetEnv = (snapshot: Record<string, string | undefined>) => {
      for (const key of Object.keys(process.env)) if (!(key in snapshot)) delete process.env[key]
      for (const [key, value] of Object.entries(snapshot)) if (value === undefined) delete process.env[key]; else process.env[key] = value
    }
    const root = realpathSync(userDataPath)
    // The environment refuses a userData that contains HOME (retired-root rule), so HOME lives beside it.
    const home = realpathSync(mkdtempSync(join(tmpdir(), "fence-1899-home-")))
    mkdirSync(join(home, "code-puppy"), { recursive: true })
    const shell = join(root, "login-shell.sh")
    // A login shell whose rc exports only the user's own proxy; everything else it prints is its inherited environment.
    const loginShell = (marker: string) => {
      writeFileSync(shell, `#!/bin/sh\nexport HTTPS_PROXY=http://127.0.0.1:7890 CP1899_MARKER=${marker}\nexec /usr/bin/env -0\n`)
      chmodSync(shell, 0o755)
    }
    const dead = await new Promise<number>((done) => {
      const probe = net.createServer().listen(0, "127.0.0.1", () => {
        const { port } = probe.address() as net.AddressInfo
        probe.close(() => done(port))
      })
    })
    const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response("reached") })
    // The harness NO_PROXY exempts 127.0.0.1 / localhost / ::1; 0.0.0.0 reaches the same local server through the agent,
    // the way /auth/token and /v1/models reach their remote hosts.
    const get = (url: string) => new Promise<string>((done) => {
      http.get(url, (response) => {
        let body = ""
        response.on("data", (chunk) => (body += chunk))
        response.on("end", () => done(`${response.statusCode} ${body}`))
      }).on("error", (error: NodeJS.ErrnoException) => done(`ERR ${error.code}`))
    })
    let restoreAgent: (() => void) | undefined
    try {
      for (const key of ["CODEPUPPY_GLOBAL_DIR", "CODEPUPPY_ENV_BASE_DIR", "CODEPUPPY_OPENCODE_HOME", "OPENCODE_CONFIG_DIR", "BUN_INSTALL", "CP1899_MARKER"]) delete process.env[key]
      process.env.HOME = home
      process.env.CODEPUPPY_USER_WORKSPACE_DIR = join(home, "code-puppy")
      __resetCodePuppyEnvironmentForTests()
      const environment = initCodePuppyEnvironment({ userDataPath, isPackaged: false, channel: "dev", appDataDir: join(root, "appData"), homeDir: home })
      writeWorkspaceTruth(layoutPaths(environment.userDataPath).workspaces, [], { ...fs, writeLayerFile })
      const probe = await prepareShellProbeFence()
      const live = Number(new URL(probe.env.HTTPS_PROXY!).port)
      expect(probe.env).toMatchObject(sidecarEgressProxyEnv(live))
      process.env.SHELL = shell
      const cachePath = layoutPaths(userDataPath).shellEnv
      const launch = { ...process.env }

      // Launch 1: its probe child saw launch 1's proxy port, which is dead once that launch exits.
      loginShell("launch-1")
      preferAppEnv(userDataPath, { ...probe, env: { ...probe.env, ...sidecarEgressProxyEnv(dead) } })
      expect(process.env.CP1899_MARKER).toBe("launch-1")

      // Launch 2: launchd's environment again; the cache applies synchronously and, as in index.ts, the global agent is
      // built from it before the background refresh settles. The agent keeps what it saw then.
      resetEnv(launch)
      loginShell("launch-2")
      preferAppEnv(userDataPath, probe)
      restoreAgent = (http as unknown as { setGlobalProxyFromEnv: () => () => void }).setGlobalProxyFromEnv()
      const deadline = Date.now() + 30_000
      while (process.env.CP1899_MARKER !== "launch-2" && Date.now() < deadline) await Bun.sleep(10)
      expect(process.env.CP1899_MARKER).toBe("launch-2")
      expect(await get(`http://0.0.0.0:${server.port}/`)).toBe("200 reached")

      // Neither the merge into main nor the cache the refresh rewrote carries the harness; the user's own proxy is kept.
      const cache = readFileSync(cachePath, "utf8")
      for (const port of [dead, live]) expect(cache).not.toContain(`127.0.0.1:${port}`)
      expect(cache).not.toContain(PACKAGE_MANAGERS_DIRNAME)
      expect(JSON.parse(cache).env.HTTPS_PROXY).toBe("http://127.0.0.1:7890")
      for (const key of ["HTTP_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "all_proxy", "no_proxy"]) expect(process.env[key]).toBeUndefined()
      expect(process.env.HTTPS_PROXY).toBe("http://127.0.0.1:7890")
      expect(Object.values(process.env).filter((value) => value?.includes(PACKAGE_MANAGERS_DIRNAME))).toEqual([])
      // The planner's cache projection is the sidecar's; the probe context it was handed stays the probe's own.
      expect(Object.entries(probe.env).filter(([, value]) => value.includes(PACKAGE_MANAGERS_DIRNAME))).toEqual([])
    } finally {
      restoreAgent?.()
      server.stop(true)
      resetEnv(launchEnv)
      __resetCodePuppyEnvironmentForTests()
      rmSync(home, { recursive: true, force: true })
    }
  })

  // R1: a user's own local proxy can be exactly the eight keys of sidecarEgressProxyEnv(port) — six URL keys on one port and
  // NO_PROXY equal to what index.ts's ensureLoopbackNoProxy leaves. Only the probe knows which port it injected; the cache side
  // must not strip by shape. The rc's session-control export is dropped on the cold-start probe too, not only after a relaunch.
  test("a user's own eight-key local proxy survives the cold-start probe, the cache and the background refresh; a session-control export does not", async () => {
    const launchEnv = { ...process.env }
    const resetEnv = (snapshot: Record<string, string | undefined>) => {
      for (const key of Object.keys(process.env)) if (!(key in snapshot)) delete process.env[key]
      for (const [key, value] of Object.entries(snapshot)) if (value === undefined) delete process.env[key]; else process.env[key] = value
    }
    const root = realpathSync(userDataPath)
    const home = realpathSync(mkdtempSync(join(tmpdir(), "fence-1899-home-")))
    mkdirSync(join(home, "code-puppy"), { recursive: true })
    const shell = join(root, "login-shell.sh")
    const user = {
      HTTP_PROXY: "http://127.0.0.1:7890",
      HTTPS_PROXY: "http://127.0.0.1:7890",
      ALL_PROXY: "http://127.0.0.1:7890",
      http_proxy: "http://127.0.0.1:7890",
      https_proxy: "http://127.0.0.1:7890",
      all_proxy: "http://127.0.0.1:7890",
      NO_PROXY: "127.0.0.1,localhost,::1",
      no_proxy: "127.0.0.1,localhost,::1",
    }
    expect(user).toEqual(sidecarEgressProxyEnv(7890))
    const loginShell = (marker: string) => {
      const exports = Object.entries({ ...user, CODEPUPPY_MIGRATE_ENABLE: "1", CP1899_MARKER: marker }).map(([key, value]) => `${key}='${value}'`)
      writeFileSync(shell, `#!/bin/sh\nexport ${exports.join(" ")}\nexec /usr/bin/env -0\n`)
      chmodSync(shell, 0o755)
    }
    try {
      for (const key of ["CODEPUPPY_GLOBAL_DIR", "CODEPUPPY_ENV_BASE_DIR", "CODEPUPPY_OPENCODE_HOME", "OPENCODE_CONFIG_DIR", "BUN_INSTALL", "CP1899_MARKER", "CODEPUPPY_MIGRATE_ENABLE", ...Object.keys(user)]) delete process.env[key]
      // What index.ts's ensureLoopbackNoProxy leaves in main before the probe fence is prepared (launch environment without NO_PROXY).
      process.env.NO_PROXY = process.env.no_proxy = SIDECAR_EGRESS_NO_PROXY
      process.env.HOME = home
      process.env.CODEPUPPY_USER_WORKSPACE_DIR = join(home, "code-puppy")
      __resetCodePuppyEnvironmentForTests()
      const environment = initCodePuppyEnvironment({ userDataPath, isPackaged: false, channel: "dev", appDataDir: join(root, "appData"), homeDir: home })
      writeWorkspaceTruth(layoutPaths(environment.userDataPath).workspaces, [], { ...fs, writeLayerFile })
      const probe = await prepareShellProbeFence()
      expect(Number(new URL(probe.env.HTTPS_PROXY!).port)).not.toBe(7890)
      process.env.SHELL = shell
      const cachePath = layoutPaths(userDataPath).shellEnv
      const launch = { ...process.env }
      const userProxyIn = (env: Record<string, string | undefined>) => Object.fromEntries(Object.keys(user).map((key) => [key, env[key]]))

      // Launch 1: no cache, so the synchronous cold-start probe applies and writes the cache.
      loginShell("launch-1")
      preferAppEnv(userDataPath, probe)
      expect(process.env.CP1899_MARKER).toBe("launch-1")
      expect(userProxyIn(process.env)).toEqual(user)
      expect(process.env.CODEPUPPY_MIGRATE_ENABLE).toBeUndefined()
      const cold = JSON.parse(readFileSync(cachePath, "utf8")).env as Record<string, string>
      expect(userProxyIn(cold)).toEqual(user)
      expect(cold.CODEPUPPY_MIGRATE_ENABLE).toBeUndefined()

      // Launch 2: the cache applies synchronously, then the background refresh rewrites it.
      resetEnv(launch)
      loginShell("launch-2")
      preferAppEnv(userDataPath, probe)
      expect(userProxyIn(process.env)).toEqual(user)
      const deadline = Date.now() + 30_000
      while (process.env.CP1899_MARKER !== "launch-2" && Date.now() < deadline) await Bun.sleep(10)
      expect(process.env.CP1899_MARKER).toBe("launch-2")
      expect(userProxyIn(process.env)).toEqual(user)
      expect(process.env.CODEPUPPY_MIGRATE_ENABLE).toBeUndefined()
      const refreshed = JSON.parse(readFileSync(cachePath, "utf8")).env as Record<string, string>
      expect(refreshed.CP1899_MARKER).toBe("launch-2")
      expect(userProxyIn(refreshed)).toEqual(user)
      expect(refreshed.CODEPUPPY_MIGRATE_ENABLE).toBeUndefined()
    } finally {
      resetEnv(launchEnv)
      __resetCodePuppyEnvironmentForTests()
      rmSync(home, { recursive: true, force: true })
    }
  })
})
