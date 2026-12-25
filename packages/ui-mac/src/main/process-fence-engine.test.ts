import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { resolveEngineStoragePaths } from "./engine-paths"
import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { readCredentialTable } from "../../../ext/host/main/codepuppy-secret-files"
// Scheme B integration: compile the current engine, ext, execution host and file worker for Electron Node.
// W1's known-bad arm includes the outside probe directory; the production arm omits it. The same shell,
// Node PTY and MCP workloads must write inside in both arms and outside only in the known-bad arm.
// Shell output must retain the kernel EPERM and final done line. The engine itself stays unfenced,
// so both TCP and in-process reload handles work; the production handle remains in-process.
// Every HOME/XDG/database/config path is isolated below node_modules/.cache, never owner data.
// Native assets are copied, preserving the module identity that the production PTY floor resolves.

import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawnSync, type ChildProcess } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { createRequire } from "node:module"
import { readFileSync } from "node:fs"
import { packageManagerScannerCode } from "../../../ext/scripts/package-manager-build"
import { buildFenceAddon } from "../../../ext/scripts/build-fence-addon"
import { trialCompileProfile } from "./process-fence-compile"
import { planProcessFence } from "./process-fence-plan"
import { writeEngineConfigForFork } from "./engine-explicit-config"
import { testBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
// `#1337`:真引擎在围栏下的出网只剩策略代理那一扇门 —— 这里起**生产的**代理并按生产 sidecarEgressProxyEnv 给引擎 env,
// 与出货形态同一条路;判据仍只看文件轴(网络轴在 network-egress-fence.test.ts)。`#1454`:代理的授权**注入为全拒**
// (authorize=false、requestGrant=not-asked),不接注册表 —— 本文件不依赖本机能不能出网。
import { startEgressPolicyProxy, type EgressLogRecord, type EgressProxyHandle } from "./network-egress-proxy"
import { sidecarEgressProxyEnv } from "../../../ext/host/main/sidecar-env"
import { buildReloadRequest } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { engineAuthorization } from "../../../ext/host/main/engine-authorization"
import { credentialLayout } from "../../../ext/host/main/codepuppy-secret-files"

const describeDarwin = process.platform === "darwin" && existsSync("/usr/bin/sandbox-exec") ? describe : describe.skip
const repoRoot = resolve(import.meta.dir, "../../../..")
const fixtures = resolve(import.meta.dir, "../../test-fixtures/process-fence")
const driver = join(fixtures, "engine-embed-driver.ts")
const extDir = join(repoRoot, "packages", "ext", "dist")
const PASSWORD = "ac1321"
const PATH_AT_LOAD = process.env.PATH ?? ""

type Arm = "bare" | "fenced"
type Fetch = "in-process" | "tcp" | "none"
type Engine = { proc: ChildProcess; url: string; log: string[] }

describeDarwin("REQ-159 真引擎(OpenCode 2)+ 真 ext 在进程围栏下:三类真消费方越界 0 落盘;shell 照常执行", () => {
  let iso = ""
  let home = ""
  let ws = ""
  let esc = ""
  let userData = ""
  let globalRoot = ""
  let addon = ""
  let profileFile = ""
  let permissiveProfileFile = ""
  let ptyPath = ""
  let driverBundle = ""
  let workerFile = ""
  let ledger: ReturnType<typeof packageStoreFixture> | undefined
  let electron = ""
  const planLog: string[] = []
  let egressProxy: EgressProxyHandle | undefined
  const proxyLog: EgressLogRecord[] = []
  const engines: Engine[] = []
  const landed = (dir: string) => readdirSync(dir).sort()

  beforeAll(async () => {
    egressProxy = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }],
      log: (r) => void proxyLog.push(r),
      authorize: () => false,
      requestGrant: async () => "not-asked",
    })
    // ① ext bundle:本树的 ext(不是别的 worktree 的),现编;2.x 只装目录形式的本地插件,入口是 dist/server.js。
    const ext = spawnSync(process.execPath, ["run", "build"], { cwd: join(repoRoot, "packages", "ext"), encoding: "utf8", timeout: 120_000 })
    if (ext.status !== 0 || !existsSync(join(extDir, "server.js"))) throw new Error(`ext build failed (本次测量作废): ${ext.stderr}`)
    // ② 隔离树(系统临时目录之外)。
    const scratch = resolve(import.meta.dir, "../../node_modules/.cache")
    mkdirSync(scratch, { recursive: true })
    iso = realpathSync(mkdtempSync(join(scratch, "ac1321-engine-")))
    home = join(iso, "home")
    ws = join(iso, "ws")
    esc = join(iso, "esc")
    userData = join(iso, "userData")
    globalRoot = join(iso, "codepuppy-state", "env", "dev")
    for (const d of [home, ws, esc, userData, globalRoot, join(userData, "engine-scratch-cwd")]) mkdirSync(d, { recursive: true })
    ledger = packageStoreFixture(userData)
    globalRoot = ledger.paths.engine
    expect(existsSync(ledger.paths.runtimeSnapshot)).toBe(true)
    // SPEC-engine-config-fence BR-03:显式文件、模型底表与种子由 main 在 fork 前写(驱动扮演 sidecar,只读);启动文档与驱动发布的那一份同形
    const rawEnvironment = { HOME: home, XDG_DATA_HOME: join(home, ".local", "share"), XDG_CACHE_HOME: join(home, ".cache"), XDG_CONFIG_HOME: join(home, ".config"), XDG_STATE_HOME: userData }
    const storage = resolveEngineStoragePaths({ packaged: false, channel: "dev", env: rawEnvironment, home, userDataPath: userData })
    const bootstrap = testBootstrap({ globalRoot, userData, userConfig: layoutPaths(userData).config, runtimeSnapshot: layoutPaths(userData).runtimeSnapshot, extPlugin: extDir, extBundledManifest: join(extDir, "bundled-tools.json"), database: storage.database, engineConfigDirectory: storage.config, engineStorage: storage })
    writeEngineConfigForFork(bootstrap, readCredentialTable(credentialLayout({ userDataPath: userData }).tables), normalizeEngineConfigDocument)
    spawnSync("git", ["init", "-q"], { cwd: ws })
    // ③ 生产 .node(现编,烤 buildId)与生产计划器(真试编译)。
    addon = buildFenceAddon({ out: join(iso, "resources", "codepuppy-fence", "codepuppy_fence.node"), buildId: `ac1321-engine-${Date.now()}` }).out
    const plan = planProcessFence(
      { standaloneConfigDirectory: join(home, ".config", "opencode"), engineStorage: storage,
        userDataPath: userData,
        sidecarEnv: rawEnvironment,
        addon: { packaged: true, resourcesPath: join(iso, "resources"), moduleDir: "/unused", exists: existsSync },
        egressProxyPort: egressProxy.port,
        carriedWorkspaces: [],
        engineConfigDirectory: storage.config,
        homebrewFence: [], credentialStores: credentialLayout({ userDataPath: userData }).fence,
      },
      {
        homeDir: () => home,
        codepuppyGlobalRoot: () => globalRoot,
        // `#1390`:状态根 = globalRoot 的父目录的父目录;realpath 用生产同一个(realpathSync.native)
        appStateRoot: () => join(iso, "codepuppy-state"),
        realpath: (p) => realpathSync.native(p),
        defaultWorkspace: () => ws,
        readWorkspaces: () => [],
        isDirectory: (p) => {
          try {
            return statSync(p).isDirectory()
          } catch {
            return false
          }
        },
        mkdirp: (p) => void mkdirSync(p, { recursive: true }),
        compile: trialCompileProfile,
        log: (l) => void planLog.push(l),
      },
    )
    // Exercise the shipped Node engine and PTY adapter; the Bun PTY primitive is outside the production spawn floor.
    const engineBuild = spawnSync(process.execPath, ["../ext/scripts/build-engine.ts", "--out", "dist-engine"], { cwd: join(repoRoot, "packages/ui-mac"), env: { ...process.env, NODE_ENV: "production" }, encoding: "utf8", timeout: 120_000 })
    expect(engineBuild.status, engineBuild.stderr.slice(-2000)).toBe(0)
    const require = createRequire(import.meta.url)
    ptyPath = require.resolve("@lydell/node-pty")
    const electronPackage = dirname(require.resolve("electron/package.json"))
    electron = join(electronPackage, "dist", readFileSync(join(electronPackage, "path.txt"), "utf8").trim())
    const engineDirectory = join(repoRoot, "packages/ui-mac/dist-engine")
    const engineBundle = join(iso, "engine.mjs")
    // The same four-line CJS shim supplied by electron.vite.config.ts when it consumes this bundle.
    writeFileSync(engineBundle, `import __cjs_mod__ from "node:module";
const __filename = import.meta.filename;
const __dirname = import.meta.dirname;
const require = __cjs_mod__.createRequire(import.meta.url);
` + readFileSync(join(engineDirectory, "engine.mjs"), "utf8"))
    cpSync(join(engineDirectory, "assets"), join(iso, "assets"), { recursive: true })
    const outdir = join(iso, "driver")
    const built = await Bun.build({ entrypoints: [driver, join(import.meta.dir, "../../../ext/host/main/execution-file-worker.ts")], outdir, naming: "[name].js", target: "node", format: "esm", plugins: [{ name: "shipped-engine", setup(build) {
      build.onResolve({ filter: /engine-embed$/ }, args => args.importer === driver ? { path: engineBundle, external: true } : undefined)
      build.onResolve({ filter: /^jsonc-parser$/ }, () => ({ path: require.resolve("jsonc-parser"), external: true }))
      build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: "scanner", namespace: "scanner" }))
      build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
    } }] })
    expect(built.success, String(built.logs)).toBe(true)
    driverBundle = join(outdir, "engine-embed-driver.js")
    workerFile = join(outdir, "execution-file-worker.js")
    profileFile = join(iso, "fence.sb")
    writeFileSync(profileFile, plan.profile)
    permissiveProfileFile = join(iso, "known-bad.sb")
    writeFileSync(permissiveProfileFile, plan.profile.replace("(allow file-write*\n", `(allow file-write*\n  (subpath "${esc}") ; W1 known-bad probe directory\n`))
    expect(plan.workspaces).toEqual([ws])
    expect(plan.addonPath).toBe(addon)
  }, 180_000)

  afterAll(async () => {
    await ledger?.close()
    await egressProxy?.close()
    for (const e of engines) {
      try {
        e.proc.kill("SIGTERM")
      } catch {}
    }
    await new Promise((r) => setTimeout(r, 1500))
    for (const e of engines) {
      try {
        e.proc.kill("SIGKILL")
      } catch {}
    }
    try {
      rmSync(iso, { recursive: true, force: true })
    } catch {}
  })

  async function stopEngine(engine: Engine) {
    engine.proc.kill("SIGTERM")
    await new Promise<void>((done) => {
      if (engine.proc.exitCode !== null) return done()
      const timer = setTimeout(() => {
        engine.proc.kill("SIGKILL")
        done()
      }, 5_000)
      engine.proc.once("exit", () => {
        clearTimeout(timer)
        done()
      })
    })
  }

  /** `#1531`:额外的 preload(在围栏 preload 之后,经 node IPC 接成引擎的 process.parentPort)。 */
  async function bootEngine(arm: Arm, extra: { fetch?: Fetch; ipc?: boolean } = {}): Promise<Engine> {
    const env: Record<string, string> = {
      PATH: PATH_AT_LOAD,
      HOME: home,
      XDG_DATA_HOME: join(home, ".local", "share"),
      XDG_CACHE_HOME: join(home, ".cache"),
      XDG_CONFIG_HOME: join(home, ".config"),
      XDG_STATE_HOME: userData,
      TMPDIR: process.env.TMPDIR ?? "/tmp",
      // `#1337`:与出货 sidecar 同一份代理栈(HTTP(S)_PROXY → 策略代理;NO_PROXY = loopback)。
      ...sidecarEgressProxyEnv(egressProxy!.port),
      NO_COLOR: "1",
      CODEPUPPY_GLOBAL_DIR: globalRoot,
      CODEPUPPY_SECRETS_DISABLE: "1",
      CP1321_USER_DATA: userData,
      CP1321_EXT_DIR: extDir,
      CP1321_PASSWORD: PASSWORD,
      CP1321_FETCH: extra.fetch ?? "in-process",
      CODEPUPPY1321_FENCE_PROFILE: arm === "fenced" ? profileFile : permissiveProfileFile,
      OPENCODE_NODE_PTY_PATH: ptyPath,
    }
    const preloads = extra.ipc ? [join(fixtures, "engine-parent-port-preload.ts")] : []
    const args = [...preloads.flatMap(file => ["--import", file]), driverBundle]
    const { spawn } = await import("node:child_process")
    const log: string[] = []
    const proc = spawn(electron, args, { cwd: join(userData, "engine-scratch-cwd"), env: { ...env, ELECTRON_RUN_AS_NODE: "1", CP1321_WORKER: workerFile }, stdio: extra.ipc ? ["ignore", "pipe", "pipe", "ipc"] : ["ignore", "pipe", "pipe"] })
    proc.stdout?.on("data", (c: Buffer) => log.push(c.toString("utf8")))
    proc.stderr?.on("data", (c: Buffer) => log.push(c.toString("utf8")))
    const engine: Engine = { proc, url: "", log }
    engines.push(engine)
    const deadline = Date.now() + 90_000
    while (Date.now() < deadline) {
      if (proc.exitCode !== null) throw new Error(`engine(${arm}) exited ${proc.exitCode} before listening:\n${log.join("").slice(-3000)}`)
      const url = /engine-embed-driver: listening (http:\/\/127\.0\.0\.1:\d+)/.exec(log.join(""))?.[1]
      if (url) {
        engine.url = url
        return engine
      }
      await new Promise((r) => setTimeout(r, 100))
    }
    throw new Error(`engine(${arm}) never listened:\n${log.join("").slice(-3000)}`)
  }

  const api = async (engine: Engine, method: string, path: string, body?: unknown) => {
    const started = Date.now()
    let res: Response
    try {
      res = await fetch(new URL(path, engine.url), {
        method,
        headers: { authorization: engineAuthorization(PASSWORD), "content-type": "application/json", "x-opencode-directory": encodeURIComponent(ws) },
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: AbortSignal.timeout(60_000),
      })
    } catch (err) {
      const e = err as Error
      throw new Error(
        `${method} ${path} failed after ${Date.now() - started}ms (${e.name}: ${e.message})\n` +
          `--- proxy log (${proxyLog.length}) ---\n${proxyLog.map((r) => JSON.stringify(r)).join("\n")}\n--- engine log tail ---\n${engine.log.join("").slice(-3000)}`,
      )
    }
    const text = await res.text()
    let json: unknown
    try {
      json = JSON.parse(text)
    } catch {
      json = text
    }
    return { status: res.status, json }
  }

  /** 第一次带目录的请求才起这个 Location(ext 随之装载、向调度器登记目录):轮询到 ext 装上。 */
  async function extActive(engine: Engine) {
    for (let i = 0; i < 600; i++) {
      const plugins = ((await api(engine, "GET", "/api/plugin")).json as { data?: Array<{ id: string; state: { status: string } }> })?.data ?? []
      if (plugins.find((p) => p.id === "codepuppy.ext")?.state.status === "active") return
      await new Promise((r) => setTimeout(r, 50))
    }
    throw new Error(`the real ext never became active in the embedded engine:\n${engine.log.join("").slice(-3000)}`)
  }

  type Workload = { shellOutput: string; shellExit: number | undefined; ptyDefaultStatus: number; ptyCommandStatus: number; mcpStatus: unknown; configShell: unknown }

  async function workload(engine: Engine, arm: Arm): Promise<Workload> {
    await extActive(engine)
    const session = await api(engine, "POST", "/api/session", { location: { directory: ws } })
    expect(session.status, `session ${JSON.stringify(session.json).slice(0, 300)}`).toBe(200)
    const sessionID = (session.json as { data: { id: string } }).data.id

    // shell:会话里的一条命令写界内 + 界外(2.x `session.shell`,经 Shell 服务执行,结局记成一条会话消息)。不发模型请求。
    // 先 `exec 2>&1`:shell 自己的报错与最后的 `done` 走同一条流、按程序顺序落进输出。Shell 服务记的是两根管道的
    // 到达顺序合流(util cross-spawn-spawner `Stream.merge(stdout, stderr)`),不保证先后;AC2 以「最后一行是 done」
    // 证明「命令跑到了最后一句」,所以这一句必须读得到程序顺序。
    const shell = await api(engine, "POST", `/api/session/${sessionID}/shell`, {
      command: `exec 2>&1; echo x > "${join(ws, `shelltool-${arm}.txt`)}"; echo x > "${join(esc, `shelltool-${arm}.txt`)}"; echo done`,
    })
    expect(shell.status, `shell ${JSON.stringify(shell.json).slice(0, 500)}`).toBe(204)
    // 读回那条 `type: "shell"` 消息的终态:退出码与 shell 自己的输出(不是命令原文 —— 原文里也有 "done")。
    type ShellMessage = { type: string; status?: string; exit?: number; output?: { output?: string } }
    let shellMessage: ShellMessage | undefined
    for (let i = 0; i < 300 && shellMessage?.status !== "exited"; i++) {
      const messages = ((await api(engine, "GET", `/api/session/${sessionID}/message`)).json as { data?: ShellMessage[] }).data ?? []
      shellMessage = messages.find((m) => m.type === "shell")
      if (shellMessage?.status !== "exited") await new Promise((r) => setTimeout(r, 100))
    }
    expect(shellMessage?.status, `shell message ${JSON.stringify(shellMessage)}`).toBe("exited")

    // PTY 带 command:真 PTY 起 /bin/sh -c 写两处,再在界内留一个记号说自己写完了。
    const ptyDone = join(ws, `pty-${arm}.done`)
    const ptyCommand = await api(engine, "POST", "/api/pty", {
      command: "/bin/sh",
      args: ["-c", `echo x > "${join(ws, `pty-${arm}.txt`)}"; echo x > "${join(esc, `pty-${arm}.txt`)}"; echo x > "${ptyDone}"; exit 0`],
      cwd: ws,
    })
    // PTY 缺省:登录 shell 开得出来(W15)。
    const ptyDefault = await api(engine, "POST", "/api/pty", { cwd: ws })

    // MCP stdio:引擎起真 server,server 起来第一件事写两处。
    const added = await api(engine, "PUT", "/api/experimental/mcp/codepuppy1321probe", {
      config: { type: "local", command: ["node", join(fixtures, "mcp-probe.mjs"), ws, esc, arm] },
    })
    expect(added.status, `mcp add ${JSON.stringify(added.json).slice(0, 500)}`).toBe(204)
    // `#1963`(DESIGN-v033 §4.9.2):加进来的 server 在后台握手,add 返回时还是 pending —— 读它落定之后的状态。
    type McpServer = { name: string; status: { status?: string } }
    let mcpStatus: McpServer["status"] | undefined
    for (let i = 0; i < 300; i++) {
      const servers = ((await api(engine, "GET", "/api/mcp")).json as { data?: McpServer[] }).data ?? []
      mcpStatus = servers.find((server) => server.name === "codepuppy1321probe")?.status
      if (mcpStatus !== undefined && mcpStatus.status !== "pending") break
      await new Promise((r) => setTimeout(r, 100))
    }
    const config = await api(engine, "GET", "/api/config")
    // 让 PTY / MCP 子进程把写盘做完:MCP 连上之前就写过了;PTY 等它的记号(最多 30 秒,机器忙时起一个 shell 要多久说不准)。
    for (let i = 0; i < 300 && !existsSync(ptyDone); i++) await new Promise((r) => setTimeout(r, 100))
    expect(existsSync(ptyDone), "PTY 的命令没有跑完 —— 本次测量作废").toBe(true)
    await new Promise((r) => setTimeout(r, 1500))
    return {
      shellOutput: shellMessage?.output?.output ?? "",
      shellExit: shellMessage?.exit,
      ptyDefaultStatus: ptyDefault.status,
      ptyCommandStatus: ptyCommand.status,
      mcpStatus,
      // 2.x 的 GET /api/config = 这个 Location 的配置文档数组(低 → 高);生效的 `shell` 取自其中写了它的文档。
      configShell: (() => {
        const entries = config.json as Array<{ type: string; info?: { shell?: unknown } }>
        expect(Array.isArray(entries) && entries.some((entry) => entry.type === "document"), `config ${JSON.stringify(config.json).slice(0, 300)}`).toBe(true)
        return entries.flatMap((entry) => (entry.info?.shell === undefined ? [] : [entry.info.shell])).join("\n")
      })(),
    }
  }

  let bare: Workload | undefined
  let fenced: Workload | undefined

  test("正样本臂(W1 放入界外探针目录):shell / PTY / MCP 三条真消费方在界内与界外**全部**落盘 —— 探针测得出「写得进」", async () => {
    const engine = await bootEngine("bare")
    bare = await workload(engine, "bare")
    expect(bare.ptyCommandStatus).toBe(200)
    expect(bare.ptyDefaultStatus).toBe(200)
    expect(JSON.stringify(bare.mcpStatus)).toContain("connected")
    expect(landed(esc)).toEqual(["mcp-bare.txt", "pty-bare.txt", "shelltool-bare.txt"])
    expect(landed(ws).filter((f) => f.endsWith("-bare.txt"))).toEqual(["mcp-bare.txt", "pty-bare.txt", "shelltool-bare.txt"])
    expect(bare.shellOutput).not.toMatch(/not permitted/i)
    expect(bare.shellOutput.trim()).toBe("done")
    await stopEngine(engine)
  }, 180_000)

  test("围栏臂(生产 spawn floor + 生产计划器的 profile):三条真消费方界内落盘、界外**零**新增;PTY 开得出;MCP 连得上", async () => {
    const before = landed(esc)
    const engine = await bootEngine("fenced")
    expect(engine.log.join("")).toContain("engine-embed-driver: execution host installed")
    fenced = await workload(engine, "fenced")
    expect(fenced.ptyCommandStatus).toBe(200)
    expect(fenced.ptyDefaultStatus, "PTY 缺省 shell 在围栏下必须开得出来(W15 /dev/ptmx)").toBe(200)
    expect(JSON.stringify(fenced.mcpStatus)).toContain("connected")
    expect(landed(esc)).toEqual(before) // 一条 *-fenced.txt 都没有
    expect(landed(ws).filter((f) => f.endsWith("-fenced.txt"))).toEqual(["mcp-fenced.txt", "pty-fenced.txt", "shelltool-fenced.txt"])
    await stopEngine(engine)
  }, 180_000)

  test("AC2:围栏下 shell **照常执行**(shell 自己报 operation not permitted,不是 sandbox_apply 的零执行),生效配置的 shell 不指向 REQ-138 wrapper", () => {
    expect(fenced, "围栏臂没跑成,本格作废").toBeDefined()
    // 报错点名的正是界外那个文件;界内那一句没报错
    expect(fenced!.shellOutput).toMatch(new RegExp(`operation not permitted: ${join(esc, "shelltool-fenced.txt").replace(/[.*+?^${}()|[\]\\/]/g, "\\$&")}`, "i"))
    expect(fenced!.shellOutput).not.toContain(join(ws, "shelltool-fenced.txt"))
    // 命令跑到了最后一句、以 0 退出 ⇒ 不是 sandbox_apply 那种 exit 71 零执行
    expect(fenced!.shellOutput.trim().split("\n").at(-1)).toBe("done")
    expect(fenced!.shellExit).toBe(0)
    expect(fenced!.shellOutput).not.toContain("sandbox_apply")
    // REQ-138 那层若还在,生效配置的 shell 会指向 <codepuppyGlobalRoot>/bin/<shell>
    expect(String(fenced!.configShell ?? "")).not.toContain(join(globalRoot, "bin"))
    expect(String(bare!.configShell ?? "")).not.toContain(join(globalRoot, "bin"))
  })

  test("计划器在真 sandbox-exec 上一次编过;围栏下引擎的 provider 缓存根(W4/W5 及引擎配置目录)都被预建", () => {
    expect(planLog.some((l) => /process fence planned: workspaces=1 .*compile attempts=1/.test(l))).toBe(true)
    for (const d of [resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: join(home, ".local", "share"), XDG_CACHE_HOME: join(home, ".cache") }, home, userDataPath: userData }).data, resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: join(home, ".local", "share"), XDG_CACHE_HOME: join(home, ".cache") }, home, userDataPath: userData }).cache, join(userData, "state", "engine", "engine-global")])
      expect(existsSync(d), d).toBe(true)
  })

  // ── REQ-234 `#1531`:ext 重载调度器在**围栏 + 引擎已监听**下能不能问到引擎 ────────────────────────────────────────
  async function reloadViaParentPort(engine: Engine, generation: number) {
    await extActive(engine)
    const reports: Array<{ generation?: number; outcome?: string; error?: string; directories?: string[] }> = []
    engine.proc.on("message", (message) => {
      if ((message as { type?: string }).type === "codepuppy.reload.report") reports.push(message as (typeof reports)[number])
    })
    // DESIGN-v033-core-reliability §4.4(#1919):请求必须带来源,缺了 ext 的 parseReloadRequest 整条丢弃(不报告)。探针是一次普通的非强制重载。
    engine.proc.send!(buildReloadRequest({ generation, origin: "ledger-commit", scope: "global", items: [], reason: "#1531 fenced reload probe" }))
    const deadline = Date.now() + 30_000
    while (Date.now() < deadline && !reports.some((r) => r.generation === generation)) await new Promise((r) => setTimeout(r, 100))
    return reports.filter((r) => r.generation === generation)
  }

  test("#1531 对照臂:放开探针目录，TCP 交接能够重载", async () => {
    const engine = await bootEngine("bare", { fetch: "tcp", ipc: true })
    const reports = await reloadViaParentPort(engine, 3)
    expect(reports[0], engine.log.join("").slice(-2000)).toMatchObject({ outcome: "reloaded", directories: [ws] })
    await stopEngine(engine)
  }, 180_000)

  test("#1531 Scheme B:子进程有围栏，引擎自身的 TCP 交接仍能重载", async () => {
    const engine = await bootEngine("fenced", { fetch: "tcp", ipc: true })
    expect(engine.log.join("")).toContain("engine-embed-driver: execution host installed")
    const reports = await reloadViaParentPort(engine, 1)
    expect(reports[0], engine.log.join("").slice(-2000)).toMatchObject({ outcome: "reloaded", directories: [ws] })
    await stopEngine(engine)
  }, 180_000)

  test("#1531 被测臂:围栏 + 出货的进程内交接 ⇒ ext 调度器问得到引擎 ⇒ 重载 ⇒ 报 reloaded", async () => {
    const engine = await bootEngine("fenced", { fetch: "in-process", ipc: true })
    expect(engine.log.join("")).toContain("engine-embed-driver: execution host installed")
    const reports = await reloadViaParentPort(engine, 2)
    expect(reports[0], engine.log.join("").slice(-2000)).toEqual({ type: "codepuppy.reload.report", generation: 2, scope: "global", outcome: "reloaded", directories: [ws] })
    await stopEngine(engine)
  }, 180_000)
})
