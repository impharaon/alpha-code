import { HOST_CODE_TIMING } from "../shared/host-code"
import { bindRuntimePluginHost, createRuntimePluginHost, runtimePluginRefusals } from "@opencode/plugin/codepuppy-runtime-plugins"
import { readRuntimeSnapshot } from "../shared/extension-runtime-snapshot-read"
import { createHostCodeRequester } from "./host-code-requester"
import { installRuntimePluginResolveGuard } from "./host-code-resolve-guard"
import { installExecutionHost } from "./execution-host"
import {
  parseFenceRevision,
  type FenceRevisionCommand,
  type FenceRevisionAck,
  type UnfenceRequest,
} from "../shared/execution-wire"
import { publishPluginMcpProxies } from "@opencode/util/codepuppy-plugin-mcp"
import * as fs from "node:fs"
import { registerHooks } from "node:module"
import * as http from "node:http"
import * as tls from "node:tls"
import { join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
// #607:注入组合体住在自己的模块里 —— 本文件的第一个 import(registerHooks)与顶层
// getParentPort() 让 sidecar.ts 无法被测试 import,注入因此长期零覆盖。见 codepuppy-config-injection.ts。
import { injectCodePuppyConfig, type CodePuppyConfigInjectionResult } from "./codepuppy-config-injection"
import { sidecarNativeSources } from "./sidecar-native-sources"
// #613 R1:ready 消息构造抽成 bun 可真执行的单元 —— 文本锚锁不住「值真的上车」,运行时闸门
// 在 sidecar-ready-message.test.ts;本文件不得字面量构造 ready 消息(接线锚断言其不存在)。
import { buildReadyMessage, type SidecarReadyMessage } from "./sidecar-ready-message"
// #858:停止命令的形状与执行住在 sidecar-stop.ts —— 本文件顶层的
// registerHooks / getParentPort() 让它无法被测试 import(与 #607 同因),真判据必须在可 import
// 的模块里跑(见 sidecar-stop.test.ts)。
import {
  parseSidecarStopCommand,
  stopSidecarEngine,
  type SidecarStopCommand,
  type StoppableEngine,
} from "./sidecar-stop"
import type { CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { prewarmInitialLocation } from "./sidecar-location-prewarm"
import { inProcessEngine, publishInProcessEngine, type EngineFetch } from "./in-process-engine"
// `#1667`(#1662 L5):OpenCode 2 嵌入 —— 选项对象、口令包装、ext 就绪判定各住在可 import 的模块里(本文件顶层副作用让它
// 无法被测试 import),真判据见 engine-server-options.test.ts、sidecar-engine-host.test.ts、sidecar-ext-ready.test.ts。
import { buildEngineServerOptions } from "./engine-server-options"
import { withEngineAuthorization } from "./engine-authorization"
import { assertExtPluginActive } from "./sidecar-ext-ready"
import { acceptCodePuppyBootstrap, assertEngineReadsBootstrap } from "./sidecar-bootstrap-gate"
import {
  createPackageManagerEnvironmentRequester,
  installPackageManagerEnvironment,
  parsePackageManagerEnvironment,
  type PackageManagerEnvironmentRequest,
} from "../shared/package-manager-environment"
import {
  publishConnectorLaunchHost,
  type ConnectorLaunchSidecarMessage,
  type PinnedFileCancel,
  type PinnedFileRequest,
} from "../../../util/src/codepuppy-connector-launch"
import { createConnectorLaunchSidecarHost } from "./connector-launch-sidecar"
// MCP 2026 §4.3:远端技能的同意由 main 持有;引擎只经这一个端口上报观察、读取决定(SkillConsentHost)。
import { publishSkillConsentHost } from "@opencode/util/codepuppy-skill-consent"
import { createSkillConsentRequester, type SkillConsentRequestMessage } from "./skill-consent-message"
// #1886 r2(Option B):main 经同一 parentPort 问引擎各 Location 发布的 MCP 运行面(任务卡、App 视图、动态技能预览)。
import { mcpRuntimes, onMcpRuntimeEvent } from "@opencode/util/codepuppy-mcp-runtime"
import { serveMcpRuntime, type McpRuntimeSidecarMessage } from "./mcp-runtime-message"
// `#1713` 契约 C:引擎配置闸门问「这个项目文件夹用户允许过没有」,读法是 #1709 的同一个。
import { answerProjectConfigView } from "./sidecar-project-config-view"
import {
  parseProjectConfigViewRequest,
  type ProjectConfigViewRequest,
  type ProjectConfigViewReply,
} from "./project-config-view-message"
import { engineProjectTrust } from "./engine-project-trust"
// DESIGN-stored-credentials-fence §4.2:本进程里凭据的值只来自主进程 —— start 消息带全表(T1)、续期推全表(T2)、引擎每次装载配置之前拉全表(P)。
// 合同与请求方在 sidecar-credentials.ts(可 import、有单测);表本身挂在 util 的 globalThis 槽上,ext 与引擎各自读。
import {
  installCodePuppyCredentialSource,
  parseCodePuppyCredentials,
  publishCodePuppyCredentials,
} from "@opencode/util/codepuppy-credentials"
import {
  createCredentialRequester,
  parseCredentialsMessage,
  publishAcknowledged,
  type CredentialsMessage,
  type CredentialsPublished,
  type CredentialsRequest,
  type CredentialsUnavailable,
} from "./sidecar-credentials"
// ADR-051:引擎进程不自封。导入引擎前安装默认 spawn floor 与沙盒文件工作进程;安装失败则不启动。
// main 渲染、试编译 profile；每次修订在新文件工作进程就绪后确认。
import { type ProcessFenceStartInput } from "./process-fence-apply"
// REQ-159 `#1322`:工作区写探针 —— renderer 问「这个目录现在写得进去吗」,答案只能由**本进程**(被围栏的那一个)
// 的沙盒文件工作进程真写一次给出;main 与引擎自身不受沙盒约束。
import {
  buildWriteProbeReply,
  parseWriteProbeCommand,
  runWorkspaceWriteProbe,
  type WorkspaceWriteProbeCommand,
  type WorkspaceWriteProbeReply,
} from "./workspace-write-probe"

// ADR-006 bridge ("two runtime worlds"). opencode's ToolRegistry dynamically imports a project's
// raw-TS tools (.opencode/tool/*.ts), and packages whose TS entry does `import "./x.js"` (e.g.
// @opencode-ai/plugin → src/index.ts → import "./tool.js") expect that to resolve to the sibling .ts.
// bun rewrites `.js`→`.ts`; the packaged Electron-Node sidecar does NOT, so those imports throw
// ERR_MODULE_NOT_FOUND → prompt_async crashes → the model never replies (looks like "no response").
// This in-thread resolve hook restores bun's behavior: when a `.js` specifier fails to resolve but the
// sibling `.ts` exists on disk, use the `.ts`. Code Puppy-only, zero opencode edits; registered at module
// load (before the server import) so it covers every runtime tool load.
registerHooks({
  resolve(specifier, context, nextResolve) {
    try {
      return nextResolve(specifier, context)
    } catch (error) {
      if (!specifier.endsWith(".js")) throw error
      let resolved: ReturnType<typeof nextResolve>
      try {
        resolved = nextResolve(`${specifier.slice(0, -3)}.ts`, context)
      } catch {
        throw error // sibling .ts also unresolvable → surface the original .js error
      }
      if (!resolved.url.startsWith("file:") || !fs.existsSync(new URL(resolved.url))) throw error
      return { ...resolved, shortCircuit: true }
    }
  },
})

type NodeHttpWithEnvProxy = typeof http & {
  setGlobalProxyFromEnv: () => void
}

type NodeTlsWithSystemCertificates = typeof tls & {
  getCACertificates: (type: "default" | "system") => string[]
  setDefaultCACertificates: (certificates: string[]) => void
}

type StartCommand = {
  type: "start"
  hostname: string
  port: number
  /** 密钥:只在这里,永不进启动文档,也不进本进程环境(I1)。 */
  password: string
  /**
   * REQ-159 `#1321`:进程围栏 —— main 已试编译通过的 profile 全文 + 原生模块绝对路径。
   * darwin 上**必须**在场:缺席即拒绝启动(没有围栏的引擎不许起)。非 darwin 没有 seatbelt,不带。
   * 在发布启动文档之前 apply;它不是给 ext / 引擎的决定。
   */
  fence?: ProcessFenceStartInput & { originalProxyEnvironment: Record<string, string | undefined> }
  /**
   * `#1698`(DESIGN-upgrade-bootstrap-config §4.2):这一代的启动文档,main 用 codepuppy-bootstrap-build.ts 构建。路径(userData /
   * 初始目录 / 会话库 / 引擎全局配置目录 / ext 目录)与 #397 的 catalog 通道都在里面。`parseCommand` 不看它;`start()` 里解析,
   * 坏了走与「darwin 缺围栏」同一条响亮失败路。
   */
  bootstrap: unknown
  packageManagerEnvironment: unknown
  /**
   * DESIGN-stored-credentials-fence §4.2 T1:Code Puppy 凭据存放点的整表(`{}` 合法)。只在内存里;`start()` 在注入与 import 引擎之前解析并发布,
   * 坏了走与「darwin 缺围栏」同一条响亮失败路。
   */
  credentials: unknown
  runtimeSnapshot?: import("../shared/extension-runtime-snapshot").ExtensionRuntimeSnapshotV1
  pluginMcpProxies?: unknown
}

type StopCommand = SidecarStopCommand
type PluginMcpProxyUpdate = { type: "plugin-mcp-proxies"; revision: number; bindings: unknown }
type SidecarCommand =
  | PluginMcpProxyUpdate
  | StartCommand
  | StopCommand
  | WorkspaceWriteProbeCommand
  | FenceRevisionCommand
  | ProjectConfigViewRequest
  | CredentialsMessage

// #613:注入失败随 ready 上报(server.ts 持有同构镜像)——引擎照常起,但 main 必须知情。
// ready 变体的形状与构造住在 sidecar-ready-message.ts(那里有真运行时闸门)。
type SidecarMessage =
  | { type: "engine.heartbeat"; refusals: import("../shared/host-code").RuntimePluginRefusal[] }
  | import("../shared/host-code").HostCodeBeginRequest
  | import("../shared/host-code").HostCodeSettle
  | { type: "plugin-mcp-proxies-ready"; revision: number }
  | SidecarReadyMessage
  | { type: "stopped" }
  | { type: "error"; error: { message: string; stack?: string } }
  | WorkspaceWriteProbeReply
  | FenceRevisionAck
  | UnfenceRequest
  | ProjectConfigViewReply
  | CredentialsRequest
  | PackageManagerEnvironmentRequest
  | CredentialsUnavailable
  | CredentialsPublished
  | ConnectorLaunchSidecarMessage
  | PinnedFileRequest
  | PinnedFileCancel
  | SkillConsentRequestMessage
  | McpRuntimeSidecarMessage

type ParentPort = {
  postMessage(message: SidecarMessage): void
  on(event: "message", listener: (event: { data: unknown }) => void): void
}

const parentPort = getParentPort()
let packageManagerRequester: ReturnType<typeof createPackageManagerEnvironmentRequester> | undefined
let connectorLaunch: ReturnType<typeof createConnectorLaunchSidecarHost> | undefined
let engine: StoppableEngine | undefined
let execution: Awaited<ReturnType<typeof installExecutionHost>> | undefined
let readProjectConfigView: (typeof import("virtual:opencode-server"))["projectConfigView"] | undefined
const credentials = createCredentialRequester((message) => parentPort.postMessage(message))
const skillConsent = createSkillConsentRequester((message) => parentPort.postMessage(message))
const mcpRuntime = serveMcpRuntime({ runtimes: mcpRuntimes, subscribe: onMcpRuntimeEvent, post: (message) => parentPort.postMessage(message) })

parentPort.on("message", (event) => {
  if (execution?.receive(event.data)) return
  if (packageManagerRequester?.receive(event.data)) return
  if (connectorLaunch?.receive(event.data)) return
  if (skillConsent.receive(event.data)) return
  if (mcpRuntime.receive(event.data)) return
  const command = parseCommand(event.data)
  if (!command) return
  if (command.type === "plugin-mcp-proxies") {
    try {
      publishPluginMcpProxies(command.bindings)
      parentPort.postMessage({ type: "plugin-mcp-proxies-ready", revision: command.revision })
    } catch {
      console.warn("Malformed plugin MCP proxy bindings from main were dropped")
    }
    return
  }
  if (command.type === "credentials") {
    // secrets 设计 v3.6 §4.3.2:写盘后有回执的推送 —— 发布之后在这同一处理函数里回执
    if ("revision" in command) publishAcknowledged(command, (reply) => parentPort.postMessage(reply))
    else if ("id" in command) credentials.receive(command)
    else publishCodePuppyCredentials(command.credentials) // T2 续期推送
    return
  }
  if (command.type === "stop") {
    credentials.close("sidecar stopping")
    packageManagerRequester?.close()
    connectorLaunch?.close()
    skillConsent.close()
    mcpRuntime.close()
    void stop()
    return
  }
  if (command.type === "write-probe") {
    if (process.platform !== "darwin")
      parentPort.postMessage(buildWriteProbeReply(command.id, runWorkspaceWriteProbe(command.directory)))
    else
      void (execution?.probe(command.directory) ?? Promise.resolve({ outcome: "unknown" as const })).then((result) =>
        parentPort.postMessage(buildWriteProbeReply(command.id, result)),
      )
    return
  }
  if (command.type === "fence-revision") {
    void (execution ? execution.revise(command) : Promise.reject(new Error("execution host unavailable"))).then(
      () => parentPort.postMessage({ type: "fence-revision-ack", revision: command.revision }),
      () =>
        parentPort.postMessage({
          type: "fence-revision-failed",
          revision: command.revision,
          detail: "file worker revision failed",
        }),
    )
    return
  }
  if (command.type === "project-config-view") {
    void answerProjectConfigView(command, {
      fetch: engine ? inProcessEngine() : undefined,
      view: readProjectConfigView,
    }).then((reply) => parentPort.postMessage(reply))
    return
  }
  void start(command)
})

async function start(command: StartCommand) {
  try {
    // REQ-159:第一步就是把本进程关进围栏 —— 在写任何文件、import 引擎之前。装不上直接抛,
    // 走下面的 catch:error IPC + exit(1),main 据此宣告这一代失败(响亮,不静默降级成无围栏服务)。
    if (process.platform === "darwin") {
      if (!command.fence) throw new Error("process fence missing from the start command on darwin")
      execution = await installExecutionHost({
        ...command.fence,
        workerFile: fileURLToPath(new URL("./execution-file-worker.js", import.meta.url)),
        post: (message) => parentPort.postMessage(message),
      })
    } else
      console.warn(
        `process fence: not available on ${process.platform} — no OS file or network sandbox on this platform`,
      )
    // DESIGN-stored-credentials-fence §4.2 T1:在注入与 import 引擎之前发布主进程交来的整表,再装上「装载前拉取」的来源(P)。
    publishCodePuppyCredentials(parseCodePuppyCredentials(command.credentials))
    publishPluginMcpProxies(command.pluginMcpProxies ?? {})
    installCodePuppyCredentialSource(() => credentials.pull())
    // `#1698`(§4.2 第 2 步):解析并发布启动文档 —— 之后本进程里的注入、ext 与引擎只从它读 main 的决定。
    const bootstrap = acceptCodePuppyBootstrap(command.bootstrap)
    const heartbeat = setInterval(() => {
      try { parentPort.postMessage({ type: "engine.heartbeat", refusals: runtimePluginRefusals() }) } catch { clearInterval(heartbeat) }
    }, HOST_CODE_TIMING.heartbeat)
    heartbeat.unref()
    const snapshot = command.runtimeSnapshot ?? readRuntimeSnapshot(bootstrap.paths.globalRoot) ?? {
      v: 1 as const,
      revision: 0,
      packages: [],
      projectTrust: [],
      enabledSkillDirs: [],
    }
    const hostCode = createHostCodeRequester((message) => parentPort.postMessage(message))
    parentPort.on("message", (event) => {
      hostCode.receive(event.data)
    })
    installRuntimePluginResolveGuard(snapshot)
    bindRuntimePluginHost(
      createRuntimePluginHost({ purpose: bootstrap.purpose, snapshot, begin: hostCode.begin, settle: hostCode.settle }),
    )
    const packageManagerEnvironment = parsePackageManagerEnvironment(command.packageManagerEnvironment)
    packageManagerRequester = createPackageManagerEnvironmentRequester(
      (message) => parentPort.postMessage(message),
      packageManagerEnvironment,
    )
    installPackageManagerEnvironment(packageManagerEnvironment, () => packageManagerRequester!.pull())
    // #1760 §4.7: this generation's ConnectorLaunchHost, published once before the engine is imported; only data crosses the port.
    if (bootstrap.launchers && bootstrap.sidecarGeneration !== undefined) {
      connectorLaunch = createConnectorLaunchSidecarHost({
        sidecarGeneration: String(bootstrap.sidecarGeneration),
        launchers: bootstrap.launchers,
        post: (message) => parentPort.postMessage(message),
      })
      publishConnectorLaunchHost(connectorLaunch.host)
    }
    // MCP 2026 §4.3:在 import 引擎之前发布;没有它,引擎里的远端技能一律不可用。
    publishSkillConsentHost(skillConsent.host)
    // #613:注入结果必须捕获并随 ready 上报 —— 注入失败 = 引擎起来了但整份 alpha 配置丢失
    // (模型全灰),不上报则 main/renderer 无从与「引擎未就绪」区分。`#1667`:注入不再经环境变量交给引擎
    // (H1 下引擎核心不读 `OPENCODE_CONFIG_CONTENT` 一类变量),结果里带着要放进 `start()` 选项的配置。
    const injection = prepareSidecarEnv(bootstrap)
    // 显式文件、模型底表与种子由 main 在 fork 前写,codepuppy.jsonc / 技能变化时由 main 的监听重写(SPEC-engine-config-fence BR-03);
    // 本进程不写也不监听,引擎对显式文件的监听照旧重载配置(不用重启)。
    ensureLoopbackNoProxy()
    useSystemCertificates()
    // 裁决书 R15 ④ / L1a armC 对 armCraw:必须在 import 引擎之前,否则 2.x 的模型请求绕开 HTTPS_PROXY 直连,在围栏下 DNS 失败。
    useEnvProxy()
    const engineModule = await import("virtual:opencode-server")
    // `#1698`(§4.2 第 4 步):引擎 bundle 认不得这份文档(迁移前的 dist-engine,或另一提交构建)⇒ 不起。
    assertEngineReadsBootstrap(engineModule)
    const { startEngine, ENGINE_VERSION, projectConfigView } = engineModule
    readProjectConfigView = projectConfigView
    // REQ-234 `#1531`:@codepuppy/ext 在**模块装载时**挂 parentPort 监听(定制中心桥 + 重载调度器),而 main 只在 ready
    // 那一刻重发排队的重载代际。引擎要等某个 Location 装插件时才 import 它 —— 常常晚于 ready,那一批就丢了。所以在
    // `start()` 之前先预载 ext 的入口(I2;2.x 每个 Location 用带 `__opencode_reload` 的新 URL 各求值一次,进程级对象
    // 由 ext 挂在 globalThis 上复用,不靠同一个 URL)。失败只记一行:是否装上由下面的 I4 判定说了算。
    const extPreload = bootstrap.paths.extPlugin
      ? import(pathToFileURL(join(bootstrap.paths.extPlugin, "server.js")).href).then(
          () => undefined,
          (error: unknown) =>
            console.warn(
              "@codepuppy/ext preload before ready failed — reload requests re-sent at ready may be lost",
              error,
            ),
        )
      : Promise.resolve()

    // 裁决书 R13 / N1:`start()` + `Transform`,不传 lifecycle。REQ-234 `#1531`(I1):`Transform` 那一刻同步发布进程内 fetch
    // —— 监听端口那张应用图的 dispatch app,外面包一层补口令。围栏拒掉连自己回环端口的连接,ext 只能走这一条。
    let inProcess: EngineFetch | undefined
    // `#1698` G3:两个引擎开关由 main 按 engineDesktopToggles 判一次写进启动文档(design §10 R9:sidecar 里只有这一个判法)
    const toggles = bootstrap.engine
    const started = await startEngine(
      buildEngineServerOptions({
        hostname: command.hostname,
        port: command.port,
        password: command.password,
        engineVersion: ENGINE_VERSION,
        databasePath: bootstrap.paths.database,
        configDirectory: bootstrap.paths.engineConfigDirectory,
        config: injection.config,
        models: { file: injection.models.file, fetch: toggles.modelsFetch },
        filewatcher: toggles.filewatcher,
        platform: process.platform,
      }),
      {
        packageManagerEnvironment,
        refreshPackageManagerEnvironment: () => packageManagerRequester!.pull(),
        onDispatch: (dispatch) => {
          inProcess = withEngineAuthorization(dispatch, command.password)
          publishInProcessEngine(inProcess)
        },
        projectTrust: engineProjectTrust,
        // R-m:配置装载等 ext 预载完,再经它进程级的 hub bridge(ext plugin.ts 的 processState)问 main。
        nativeSources: sidecarNativeSources(extPreload),
      },
    )
    engine = started
    const fetch = inProcess!

    // #857:在 renderer 第一次要模型之前,经进程内 fetch 把初始 Location 与模型目录拉起来;不论结局都随 ready 上报(#881)。
    const prewarmResult = await prewarmInitialLocation({ request: fetch }, bootstrap.paths.initialDirectory, {
      password: command.password,
    })
    await extPreload
    if (prewarmResult.outcome === "ready") console.log("initial governed catalog location prewarmed")
    else console.warn("initial governed catalog location prewarm did not become ready", prewarmResult)
    // I4(裁决书 R22):ext 在初始目录上没装上 = 那里没有 Code Puppy 的执行闸 ⇒ 不报 ready,走下面同一条 fail-closed 路。
    await assertExtPluginActive(fetch, bootstrap.paths.initialDirectory, bootstrap.paths.extPlugin)
    parentPort.postMessage(buildReadyMessage(injection, prewarmResult))
  } catch (error) {
    parentPort.postMessage({ type: "error", error: serializeError(error) })
    setImmediate(() => process.exit(1))
  }
}

async function stop() {
  try {
    await stopSidecarEngine(engine)
    await execution?.close()
  } finally {
    engine = undefined
    parentPort.postMessage({ type: "stopped" })
    setImmediate(() => process.exit(0))
  }
}

function prepareSidecarEnv(bootstrap: CodePuppyBootstrap): CodePuppyConfigInjectionResult {
  // `XDG_*` 必须在 import 引擎之前定好:上游在模块装载时就按它们算全局根目录(`@opencode/util/global-roots`,裁决书 N4)。
  // 口令不再进本进程环境(I1):ext 走进程内 fetch,包装层补口令;环境里的值会被引擎派生的每个 shell / MCP 子进程继承。
  Object.assign(process.env, {
    XDG_DATA_HOME: bootstrap.paths.engineStorage.dataHome,
    XDG_CACHE_HOME: bootstrap.paths.engineStorage.cacheHome,
    XDG_STATE_HOME: bootstrap.paths.engineStorage.stateHome,
    OPENCODE_CONFIG_DIR: bootstrap.paths.engineStorage.config,
  })
  // codepuppy.jsonc 缺席(null)= REQ-059 逃生阀置位,main 构建文档时已判过
  return injectCodePuppyConfig(
    bootstrap.paths.userData,
    bootstrap.paths.extPlugin,
    bootstrap.registryChannel,
    bootstrap.paths.userConfig ?? null,
  )
}

function ensureLoopbackNoProxy() {
  const loopback = ["127.0.0.1", "localhost", "::1"]
  const upsert = (key: string) => {
    const items = (process.env[key] ?? "")
      .split(",")
      .map((value: string) => value.trim())
      .filter((value: string) => Boolean(value))

    for (const host of loopback) {
      if (items.some((value: string) => value.toLowerCase() === host)) continue
      items.push(host)
    }

    process.env[key] = items.join(",")
  }

  upsert("NO_PROXY")
  upsert("no_proxy")
}

function useSystemCertificates() {
  try {
    const nodeTls = tls as NodeTlsWithSystemCertificates
    nodeTls.setDefaultCACertificates([
      ...new Set([...nodeTls.getCACertificates("default"), ...nodeTls.getCACertificates("system")]),
    ])
  } catch (error) {
    console.warn("failed to load system certificates", error)
  }
}

function useEnvProxy() {
  try {
    ;(http as NodeHttpWithEnvProxy).setGlobalProxyFromEnv()
  } catch (error) {
    console.warn("failed to load proxy environment", error)
  }
}

function parseCommand(value: unknown): SidecarCommand | undefined {
  if (!value || typeof value !== "object") return
  if (
    "type" in value &&
    value.type === "plugin-mcp-proxies" &&
    "revision" in value &&
    Number.isSafeInteger(value.revision) &&
    "bindings" in value
  )
    return value as PluginMcpProxyUpdate
  const command = value as Partial<
    StartCommand | StopCommand | WorkspaceWriteProbeCommand | FenceRevisionCommand | ProjectConfigViewRequest
  >
  if (command.type === "stop") return parseSidecarStopCommand(value)
  if (command.type === "write-probe") return parseWriteProbeCommand(value)
  if (command.type === "fence-revision") return parseFenceRevision(value)
  if (command.type === "project-config-view") return parseProjectConfigViewRequest(value)
  if ((value as { type?: unknown }).type === "credentials") {
    const message = parseCredentialsMessage(value)
    if (!message) console.warn("Code Puppy credentials: a malformed credentials message from main was dropped")
    return message
  }
  if (command.type !== "start") return
  if (typeof command.hostname !== "string") return
  if (typeof command.port !== "number") return
  if (typeof command.password !== "string") return
  const fence = parseFence(command.fence)
  return {
    type: "start",
    hostname: command.hostname,
    port: command.port,
    password: command.password,
    ...(fence ? { fence } : {}),
    packageManagerEnvironment: command.packageManagerEnvironment,
    bootstrap: command.bootstrap,
    credentials: command.credentials,
    pluginMcpProxies: command.pluginMcpProxies,
  }
}

/** 形状不对就当没有(darwin 上随后被 installProcessFence 拒掉,而不是带着半个计划去 apply)。 */
function parseFence(value: unknown): StartCommand["fence"] {
  if (!value || typeof value !== "object") return
  const fence = value as Partial<NonNullable<StartCommand["fence"]>>
  if (typeof fence.profile !== "string" || typeof fence.addonPath !== "string") return
  if (
    !fence.originalProxyEnvironment ||
    typeof fence.originalProxyEnvironment !== "object" ||
    Object.values(fence.originalProxyEnvironment).some((value) => value !== undefined && typeof value !== "string")
  )
    return
  return {
    profile: fence.profile,
    addonPath: fence.addonPath,
    originalProxyEnvironment: fence.originalProxyEnvironment,
  }
}

function serializeError(error: unknown) {
  if (error instanceof Error) return { message: error.message, stack: error.stack }
  return { message: String(error) }
}

function getParentPort() {
  const port = process.parentPort as ParentPort | undefined
  if (!port) throw new Error("Sidecar parent port unavailable")
  return port
}
