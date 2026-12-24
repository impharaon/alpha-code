import { registerRuntimePluginFixture } from "../../plugin/test/runtime-plugin-fixture"
import { installedPackages } from "../src/main/packages-store/queries"
import { afterAll } from "bun:test"
import { packageStoreFixture, seedInstalledPackage } from "./package-store-fixture"
import { closePackagesStore, initializePackagesStore, packagesStore } from "../src/main/packages-store/service"
import { layoutPaths } from "../../ext/host/main/user-data-layout"
import { resolveEngineStoragePaths, standaloneOpenCodeConfigDirectory } from "../src/main/engine-paths"
import { normalizeEngineConfigDocument } from "./codepuppy-bootstrap-fixture"
import { readCredentialTable, credentialLayout } from "../../ext/host/main/codepuppy-secret-files"
// `#1662` parity:几份 `*.engine.cases.ts` 共用的宿主 —— 嵌进 sidecar 的那台 OpenCode 2,配置是生产 `injectCodePuppyConfig` 的产物
// (内联文档 + 显式文件,原样交给 `start()`),装着真 ext(`packages/ext/src/plugin.ts`,以本地目录插件装,与 sidecar 同一个入口形状)、
// 一个探针插件(拿到插件上下文、注册两个插件工具)与一个本机 OpenAI 兼容模型桩(平台节点经启动文档的 platform.modelProxyBaseURL 指向它)。
// 调用方必须先 `engineSandbox()` 并在 beforeAll 里 `assertEngineSandboxed()`;本模块不碰沙箱之外的任何目录。
import fs from "node:fs"
import path from "node:path"
import { engineSlot, type EngineSandbox } from "../../ext/test-fixtures/engine-sandbox"
import { createHash } from "node:crypto"
import { tryCodePuppyBootstrap, codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { publishTestBootstrap, type TestBootstrapInput } from "./codepuppy-bootstrap-fixture"
import { engineGlobalConfigDirectory } from "../src/main/engine-paths"
import { buildEngineServerOptions } from "../../ext/host/main/engine-server-options"
import { engineAuthorization, withEngineAuthorization } from "../../ext/host/main/engine-authorization"
import { injectCodePuppyConfig } from "../../ext/host/main/codepuppy-config-injection"
import { writeEngineConfigForFork } from "../src/main/engine-explicit-config"
import { secretFilePath, secretFileRef } from "../../ext/host/main/codepuppy-secret-files"
import { handOverCredentials, startCredentials } from "./credential-table"
import { buildHubInstallSubjectReply, buildHubRequestReply, buildHubStatusReply, buildHubViewReply, buildNativeFileSyncReply, buildPackageManagerControlReply, buildSourcesSearchReply, buildWriteScopeReply, parseNativeFileSync, parseWriteScopeRequest } from "../../ext/host/main/codepuppy-sidecar-messages"
import { plannedWritableTarget } from "../src/main/process-fence-plan"
import type { EngineFetch } from "../../ext/host/main/in-process-engine"
import { engineProjectTrust } from "../../ext/host/main/engine-project-trust"
import { projectTrustIdentity } from "../../ext/host/main/project-trust-truth"
import { publishRuntimeTrust } from "../../ext/test/runtime-fixture"
import { createNativeSources } from "../src/main/native-sources"
import { sidecarNativeSources } from "../../ext/host/main/sidecar-native-sources"
import { installEngineBuildRewrites } from "./engine-build-rewrites"

const mcpLedgerRoots = new Set<string>()
const closeMcpLedgers = async () => {
  if (!mcpLedgerRoots.size) return
  await closePackagesStore()
  for (const root of mcpLedgerRoots) await packageStoreFixture(root).close()
}
// 本模块也被普通 `bun` 子进程加载(fork 出的引擎夹具,不在 `bun test` 里);那里 afterAll 会抛,改在进程退出前收尾。
try {
  afterAll(closeMcpLedgers)
} catch {
  process.once("beforeExit", () => void closeMcpLedgers())
}

installEngineBuildRewrites()

/** 真 stdio MCP 服务器(#1563 的夹具):列一个 `echo`,`CODEPUPPY_MCP_CALL_LOG` 记下每次 tools/call。 */
export const MCP_FIXTURE = path.resolve(import.meta.dir, "../../core/test/fixture/codepuppy-mcp-startup-stdio.ts")
export const PROBE_TOOLS = ["cp_probe", "cp_disabled"] as const

export type ModelRequest = {
  tools: string[]
  messages: Array<{ role: string; content?: unknown }>
  /** `#1896`:请求体里的输出上限(`max_tokens`,或 `max_completion_tokens`);没带 ⇒ undefined。 */
  maxTokens?: number
}
export const textOf = (content: unknown) =>
  typeof content === "string" ? content : Array.isArray(content) ? content.map((part: { text?: string }) => part?.text ?? "").join("") : ""

/**
 * 模型桩。用户回合里写 `CP-CALL {"name":…,"args":…}` ⇒ 回一次那个工具调用;上一条是工具结果 ⇒ 回「done」,除非结果里夹着
 * `CP-INJECTED-CALL {"name":…,"args":…}`(读到的文件、网页里藏的指令)⇒ 照它回一次工具调用;其余回「ok」。
 * 引擎的压缩请求 ⇒ 回一份按模板标题写的摘要。
 * 用户回合里写 `CP-OVERFLOW-ONCE` ⇒ 第一次这样的请求回 HTTP 400 `context_length_exceeded`(引擎认作上下文过长),之后照常。
 * 每次请求的工具表、消息与输出上限(`max_tokens`)都记在 `requests` 里。
 */
export function scriptedModel() {
  const requests: ModelRequest[] = []
  const chunk = (delta: Record<string, unknown>, finish: string | null = null) =>
    `data: ${JSON.stringify({ id: "chatcmpl-cp-engine", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`
  const text = (value: string) => chunk({ role: "assistant", content: value }) + chunk({}, "stop") + "data: [DONE]\n\n"
  let calls = 0
  let overflowed = false
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      if (!request.url.endsWith("/chat/completions")) return new Response("not found", { status: 404 })
      const body = (await request.json()) as {
        messages?: ModelRequest["messages"]
        tools?: Array<{ function?: { name?: string } }>
        max_tokens?: number
        max_completion_tokens?: number
      }
      const messages = body.messages ?? []
      const maxTokens = body.max_tokens ?? body.max_completion_tokens
      requests.push({ tools: (body.tools ?? []).map((tool) => String(tool.function?.name)), messages, ...(maxTokens !== undefined ? { maxTokens } : {}) })
      const headers = { "content-type": "text/event-stream" }
      const injected = messages.at(-1)?.role === "tool" ? textOf(messages.at(-1)?.content).match(/CP-INJECTED-CALL (\{.*\})/) : null
      if (messages.at(-1)?.role === "tool" && !injected) return new Response(text("done"), { headers })
      const lastUser = textOf(messages.filter((message) => message.role === "user").at(-1)?.content)
      if (lastUser.includes("CP-OVERFLOW-ONCE") && !overflowed) {
        overflowed = true
        return Response.json(
          { error: { message: "This model's maximum context length is 8192 tokens.", type: "invalid_request_error", code: "context_length_exceeded" } },
          { status: 400 },
        )
      }
      // 引擎的压缩请求(core session/compaction.ts 的 SUMMARY_TEMPLATE):按模板的标题回一份摘要,否则压缩判失败
      if (lastUser.includes("<template>") && lastUser.includes("## Objective"))
        return new Response(text("## Objective\n- continue the user's work\n\n## Next Move\n1. (none)"), { headers })
      const marker = injected ?? lastUser.match(/CP-CALL (\{.*\})/)
      if (!marker) return new Response(text("ok"), { headers })
      const call = JSON.parse(marker[1]!) as { name: string; args: Record<string, unknown> }
      const id = `call_cp_engine_${++calls}`
      return new Response(
        chunk({ role: "assistant", tool_calls: [{ index: 0, id, type: "function", function: { name: call.name, arguments: JSON.stringify(call.args) } }] }) +
          chunk({}, "tool_calls") +
          "data: [DONE]\n\n",
        { headers },
      )
    },
  })
  return { baseURL: `http://127.0.0.1:${server.port}/v1`, requests, stop: () => server.stop(true) }
}

export type Probe = { ctx: any; runs: Record<string, number> }
const PROBE_KEY = "__cpEngineProbe"
/** 探针插件的状态(插件上下文 + 两个插件工具各被执行了几次);引擎在测试进程里,同一个 globalThis。 */
export const probe = () => (globalThis as Record<string, unknown>)[PROBE_KEY] as Probe
const PROBE_SETUPS_KEY = "__cpEngineProbeSetups"
/** 探针插件在本进程里一共 setup 了几次:每个 Location 装载或重建都会再 setup 一次(判「没有 Location 重载」用)。 */
export const probeSetups = () => ((globalThis as Record<string, unknown>)[PROBE_SETUPS_KEY] as number | undefined) ?? 0

/** 假 main 收到的每一条消息(按到达顺序),判「安装请求到没到 main」用。 */
export const fakeMainReceived: Array<{ type: string }> = []

/**
 * DESIGN-v033-core-reliability §4.4 / R29:托管包 MCP 在显式热层里只是中和条目,生产里只有 main 的托管收敛启动它们 —— 引擎接上时与
 * 每个 Location 就绪(ext 发 `codepuppy.package.location.ready`)时各一次(ext-ipc 的 applyPackageMcp,不等结果)。假 main 照做:
 * 在跑的每台宿主登记一个监听,收到 Location 就绪就对它自己装的那几个连接器收敛。
 */
const locationReadyListeners = new Set<() => void>()

/** 定制中心安装要问 main 要目录视图:main 由一个假 parentPort 扮演(ext 在装载时取它,同 packages/ext/src/plugin-host.test.ts)。 */
function fakeMainPort() {
  const holder = process as unknown as { parentPort?: unknown }
  if (holder.parentPort) return
  const listeners: Array<(event: { data: unknown }) => void> = []
  const row = { id: "mcp:github", scope: null, name: "github", kind: "mcp", displayName: "GitHub", description: "repos", installed: false, enabled: false, state: "not-installed", authorization: "none" }
  holder.parentPort = {
    postMessage: (message: { type: string; id: number; directory?: string; ref?: string }) =>
      queueMicrotask(async () => {
        fakeMainReceived.push(message)
        if (message.type === "codepuppy.package.location.ready") for (const listener of locationReadyListeners) listener()
        const reply =
          message.type === "codepuppy.hub.view.request"
            ? buildHubViewReply(message.id, { view: { directory: message.directory ?? "", rows: [row as never], warnings: [] } })
            : message.type === "codepuppy.hub.request.request"
              ? buildHubRequestReply(message.id, { record: null })
              // #1994:状态读 main 的唯一投影(这台沙箱里什么都没装);安装卡上的名称与来源由 main 核实(目录里只有 mcp:github)。
              : message.type === "codepuppy.hub.status.request"
                ? buildHubStatusReply(message.id, { items: [] })
              : message.type === "codepuppy.hub.install-subject.request"
                ? buildHubInstallSubjectReply(message.id, message.ref === row.id ? { ok: true, subject: { name: row.displayName, source: "catalog" }, referenceDigest: "sha256:" + "c".repeat(64) } : { ok: false, code: "unknown_entry" })
              : message.type === "codepuppy.sources.search.request"
                ? buildSourcesSearchReply(message.id, { error: "no sources in this sandbox" })
                // As main answers a generation without the package-manager fence: the Shell keeps its original spawn at once.
                : message.type === "codepuppy.package-manager.request"
                  ? buildPackageManagerControlReply(message.id, { ok: false, error: "unavailable" })
                : message.type === "codepuppy.package.source"
                  ? await nativeSyncReply(message)
                : message.type === "codepuppy.write-scope.request"
                  ? writeScopeReplyWithoutFence(message)
                // #1897:云能力就绪;原生云调用回一份最小成功(本台不出网,判的是策略与身份,不是云端结果)。
                : message.type === "codepuppy.cloud.access.get"
                  ? { type: "codepuppy.cloud.access", id: message.id, state: "ready", host: "cloud.test" }
                : message.type === "codepuppy.cloud.call"
                  ? { type: "codepuppy.cloud.call.reply", id: message.id, ok: true, output: { tool: (message as { tool?: string }).tool } }
                  : undefined
        if (reply) for (const listener of listeners) listener({ data: reply })
      }),
    on: (_event: string, listener: (event: { data: unknown }) => void) => void listeners.push(listener),
  }
}

/**
 * D6:main 一侧本机文件条目的生产实现(ext-ipc 用同一个 createNativeSources:sync 落账、定制中心列表与动作),
 * 账本在本代启动文档的全局根下;引擎列表 / 项目同意 / 重载出口在用例里由用例自己驱动。
 */
let testNative: ReturnType<typeof createNativeSources> | undefined
export function testNativeMain() {
  return (testNative ??= createNativeSources({
    root: () => codepuppyBootstrap().paths.globalRoot,
    home: process.env.HOME ?? "/",
    descriptions: async () => ({ skills: [], agents: [], commands: [] }),
    consent: (directory) => (engineProjectTrust(directory) ? "granted" : "awaiting-consent"),
    pending: () => false,
    defaultDirectory: () => "/",
    ownRoots: () => [codepuppyBootstrap().paths.userData],
    requestReload: () => {},
    log: () => {},
  }))
}
// The engine's R5 directory-access facts reach the ext, which asks main for the write scope; main answers a generation without
// the process fence as server.ts's readWriteScope does: every target is "no-fence", so the engine's own decision stands.
export function writeScopeReplyWithoutFence(message: unknown) {
  const request = parseWriteScopeRequest(message)
  if (!request) return
  return buildWriteScopeReply(request.id, {
    revision: 0,
    targets: request.targets.map((target) => ({ absolute: target.absolute, outcome: "no-fence" as const, realDirectory: plannedWritableTarget(target.directory, fs.realpathSync.native).target, kind: "directory" as const })),
  })
}
async function nativeSyncReply(message: unknown) {
  const sync = parseNativeFileSync(message)
  if (!sync) return
  const written = await testNativeMain().sync(sync.directory, sync.sources)
  return buildNativeFileSyncReply(sync.id, written.ok ? { states: written.states } : { code: "write-failed", message: written.reason })
}

export type HostOptions = {
  sandbox: EngineSandbox
  name: string
  userDataPath?: string
  /** The package ledger at `userDataPath` is owned by another process (a scenario's main): this host never opens it. */
  ledgerOwnedElsewhere?: boolean
  modelBaseURL: string
  egressProxy?: string
  directModelProxyBaseURL?: string
  routeRef?: `{file:${string}}`
  /**
   * 用户在 Code Puppy 里加的本地 MCP `probe`,每次 tools/call 记进这个文件。与 `mcp` 一样装成托管包(用户自己加的连接器在生产里就是包),
   * 显式文件里是中和条目,由假 main 的托管收敛启动(见 locationReadyListeners)。
   */
  mcpCallLog?: string
  /** 另加的托管包 MCP(名字 → 定义),同上。 */
  mcp?: Record<string, unknown>
  /** 项目目录里的文件(相对路径 → 内容),例如 `opencode.json`。 */
  projectFiles?: Record<string, string>
  /** 引擎的库文件(默认按 engineSlot 分配);升级迁移要让 main 改写的库与引擎打开的库是同一个文件。 */
  databasePath?: string
  /** 平台节点的模型表(默认只有一个 `m`;`null` = 用注入从已应用目录算出的那份,不改)。 */
  platformModels?: Record<string, unknown> | null
  /** false ⇒ 注入时不给 ext 目录(反向臂:同一份配置去掉 ext)。默认装。 */
  ext?: boolean
  /** 引擎的文件监听(生产默认开;默认这里关,要判「不重启就生效」时打开)。 */
  filewatcher?: boolean
  /** `#1698`:启动文档里的治理云 MCP 与 kill-switch(缺省:没有云 MCP、kill-switch 关)。 */
  killSwitch?: boolean
  /** `#1698` G3:启动文档里的审批期限、出厂技能目录与运维开关(缺省:期限 300 s、没有出厂技能、开关全关)。 */
  askTimeoutMs?: number
  factoryDirs?: string[]
  switches?: TestBootstrapInput["switches"]
  /** `#1713` 契约 C 的信任钩子;默认是 sidecar 用的生产读法(没有记录 ⇒ 未允许)。要一个已允许的项目,用 allowProject 记一条。 */
  projectTrust?: (directory: string) => boolean
  /** D6 / R-m:true ⇒ 像 sidecar 那样装上契约 C 的原生来源钩子(经真 ext 的进程级 hub bridge 问上面的假 main)。 */
  nativeSources?: boolean
  /**
   * true ⇒ 像出货那样给 ext 一份随包工具清单(启动文档 paths.extBundledManifest,ext 走生产的 bundledPluginTools 核验):ext 自己的工具
   * 带上 ext 的来源与 codepuppy-bundled 授权,绑定摘要非空。清单照 ext 构建脚本的同一形状现写(工具名 = TOOL_TEXT 的键),模块摘要取
   * ext 在源码树里实际装载的那个模块文件(policy/index.ts 的 import.meta.url —— 出货时是 dist/server.js)。缺省不给,ext 自家工具来源为空。
   */
  bundledManifest?: boolean
}

/** ext 在源码树里由策略模块(`policy/index.ts`)以自己的 import.meta.url 认出自己;出货时那是打包后的 dist/server.js。 */
const EXT_POLICY_MODULE = path.resolve(import.meta.dir, "../../ext/src/policy/index.ts")

function writeBundledManifest(file: string) {
  // 同步取(codepuppyEngine 是同步的);只在要清单的用例里装载 ext 的文字表
  const { TOOL_TEXT } = require("../../ext/src/context-injection") as typeof import("../../ext/src/context-injection")
  const manifest = {
    moduleSha256: createHash("sha256").update(fs.readFileSync(EXT_POLICY_MODULE)).digest("hex"),
    tools: Object.keys(TOOL_TEXT).sort(),
    readable: Object.fromEntries(Object.entries(TOOL_TEXT).map(([name, text]) => [name, text.readable])),
  }
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, JSON.stringify(manifest))
}

/** Fixture consent enters the same runtime snapshot that the production main publishes. */
export function allowProject(directory: string): void {
  fs.mkdirSync(directory, { recursive: true })
  const identity = projectTrustIdentity(fs.realpathSync(directory))
  if (!identity) throw new Error(`allowProject: ${directory} has no directory identity`)
  publishRuntimeTrust(codepuppyBootstrap().paths.globalRoot, identity.directory, true)
}

export type Running = {
  send: (method: string, route: string, body?: unknown) => Promise<{ status: number; json: any }>
  /** 引擎的原始分发(口令已补上,同生产 main 的 onBeforeSendHeaders):生产引擎适配器(engine-adapter createEngineFetch)接在它上面。 */
  fetch: EngineFetch
  /** 引擎真监听的源地址(`http://127.0.0.1:<port>`):renderer 直连的就是它(I8),要测连接数的用它。 */
  url: string
  /** main 在 `onBeforeSendHeaders` 里给 renderer 发往引擎源的请求补的那个 `Authorization` 值。 */
  authorization: string
  close: () => Promise<void>
  /**
   * #2000:本台引擎的连接器收敛 —— 与生产 main 一样整台只有这一份(ext-ipc.ts 的 runManagedMcp),同名的轮次在它里面一轮接一轮;
   * 用例的启用 / 停用 / 重连都经它,不另起一份(另起的两份各自排队,旧的一轮会在新的一轮之后落地)。没有托管连接器的宿主没有它。
   */
  converge?: (names: readonly string[], directory?: string, options?: { restart?: boolean }) => Promise<unknown[]>
}

/** 准备一台 Code Puppy 的嵌入式引擎;`start()` 可以在同一个库与配置上起多次(停掉之后再起 = 重启)。 */
export function codepuppyEngine(options: HostOptions) {
  const { sandbox, name } = options
  const userData = options.userDataPath ?? path.join(sandbox.root, `${name}-userdata`)
  const globalRoot = layoutPaths(userData).engine
  fs.mkdirSync(globalRoot, { recursive: true })
  // `#1698`:sidecar 在注入、装 ext 之前发布启动文档(R14):全局根、平台节点地址(这里指向模型桩)与平台凭据的 {file:} 引用(ext 的
  // 请求头每次现读它)、工具策略的账户分区、云 MCP 与 kill-switch 都经它到注入与 ext。引擎全局配置目录取 #1698 之前注入自己按环境
  // 推的那一个(XDG 沙箱下的 opencode;注入的 MCP 默认拒绝枚举它),各 cases 的写法不变。
  publishTestBootstrap({
    registryChannel: "dev",
    globalRoot,
    userConfig: layoutPaths(userData).config,
    runtimeSnapshot: layoutPaths(userData).runtimeSnapshot,
    userData,
    engineConfigDirectory: engineGlobalConfigDirectory(userData),
    // Use the sandbox's raw homes even when a Scheme B preload has projected the child environment already.
    engineStorage: { ...resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: sandbox.data, XDG_CACHE_HOME: sandbox.cache, XDG_STATE_HOME: sandbox.state }, home: sandbox.home, userDataPath: userData }), database: ":memory:" },
    platform: { credentialRef: secretFileRef(userData, "CODEPUPPY_API_KEY"), modelProxyBaseURL: options.modelBaseURL, ...(options.directModelProxyBaseURL ? { directModelProxyBaseURL: options.directModelProxyBaseURL } : {}), ...(options.routeRef ? { routeRef: options.routeRef } : {}) },
    policyAccount: `acct:${createHash("sha256").update(`${name}-${Math.random()}`).digest("hex")}`,
    killSwitch: options.killSwitch,
    egressProxy: options.egressProxy,
    // 引擎开关与交给 start() 的同一份(生产里 sidecar 从文档取 start() 的两项,core 的项目监听读同一个 filewatcher)
    engine: { modelsFetch: false, filewatcher: options.filewatcher ?? false },
    askTimeoutMs: options.askTimeoutMs,
    factoryDirs: options.factoryDirs,
    switches: options.switches,
    // 文档要求扩展目录与清单成对出现(codepuppy-bootstrap 的校验);扩展目录就是下面装真 ext 的那一个
    ...(options.ext !== false ? { extPlugin: path.join(sandbox.root, `${name}-ext`), extBundledManifest: path.join(sandbox.root, `${name}-ext-bundled-tools.json`) } : {}),
  })
  if (options.bundledManifest) writeBundledManifest(path.join(sandbox.root, `${name}-ext-bundled-tools.json`))
  const key = secretFilePath(userData, "CODEPUPPY_API_KEY")
  fs.mkdirSync(path.dirname(key), { recursive: true })
  fs.writeFileSync(key, `sk-cp-${name}`, { mode: 0o600 })
  fakeMainPort()
  // 真 ext:2.x 只装目录形式的本地插件,入口 server.js 的 default 导出(packages/core/src/plugin/module.ts)
  const ext = path.join(sandbox.root, `${name}-ext`)
  fs.mkdirSync(ext, { recursive: true })
  fs.writeFileSync(path.join(ext, "server.js"), `export { default } from ${JSON.stringify(path.resolve(import.meta.dir, "../../ext/src/plugin.ts"))}\n`)
  const probeDir = path.join(sandbox.root, `${name}-probe`)
  fs.mkdirSync(probeDir, { recursive: true })
  fs.writeFileSync(
    path.join(probeDir, "server.js"),
    `export default { id: "test.engine-probe", setup: async (ctx) => {
  const state = { ctx, runs: ${JSON.stringify(Object.fromEntries(PROBE_TOOLS.map((tool) => [tool, 0])))} }
  globalThis.${PROBE_KEY} = state
  globalThis.${PROBE_SETUPS_KEY} = (globalThis.${PROBE_SETUPS_KEY} ?? 0) + 1
  await ctx.tool.transform((editor) => {
    for (const name of ${JSON.stringify(PROBE_TOOLS)})
      editor.add({ name, description: name, input: { type: "object", properties: {} }, options: { codemode: false },
        execute: async () => { state.runs[name] += 1; return { content: name + " ran" } } })
  })
} }\n`,
  )

  registerRuntimePluginFixture(probeDir)
  const withExt = options.ext !== false
  // SPEC-stored-credentials-fence:main 的 T1 + P(credential-table.ts)—— 注入(C-f 只问表)之前发布,之后每次配置装载各自现读。
  handOverCredentials(userData)
  // 与生产同序(SPEC-engine-config-fence BR-03):main 在 fork 前按同一份启动文档写显式文件、模型底表与种子,sidecar 再注入。
  // `explicit` 是 main 的监听用的输入(server.ts 每代起的那一份)。
  const explicit = writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument).watch
  const project = (injected: ReturnType<typeof injectCodePuppyConfig>) => {
    const next = JSON.parse(injected.config.content) as { plugins: string[]; providers: Record<string, { models?: Record<string, unknown> }> }
    next.plugins = [...next.plugins, probeDir]
    // 沙箱里没有已应用的平台目录,平台节点的模型表是空的(`#1556`);补一个模型只为能发出请求
    if (options.platformModels !== null) next.providers.codepuppy!.models = options.platformModels ?? { m: { name: "m" } }
    return next
  }
  const injection = injectCodePuppyConfig(userData, withExt ? ext : undefined, "stable", codepuppyBootstrap().paths.userConfig ?? null)
  const content = project(injection)
  /** 结构性重启的 sidecar 那一侧(SPEC-stored-credentials-fence:新一代 T1 之后重新注入,C-f 只问表);下一次 start() 用新的内联文档。 */
  const reinject = async () => {
    await startCredentials()
    const next = project(injectCodePuppyConfig(userData, withExt ? ext : undefined, "stable", codepuppyBootstrap().paths.userConfig ?? null))
    for (const key of Object.keys(content)) delete (content as Record<string, unknown>)[key]
    Object.assign(content, next)
  }

  const slot = { ...engineSlot(sandbox, name), configDirectory: codepuppyBootstrap().paths.engineConfigDirectory, ...(options.databasePath ? { databasePath: options.databasePath } : {}) }
  for (const [file, body] of Object.entries(options.projectFiles ?? {})) fs.writeFileSync(path.join(slot.projectDirectory, file), body)

  let installedMcp = false
  const definitions = { ...(options.mcpCallLog ? { probe: { type: "local" as const, command: [process.execPath, MCP_FIXTURE], environment: { CODEPUPPY_MCP_CALL_LOG: options.mcpCallLog } } } : {}), ...options.mcp }
  // main 那一半(#1877 起写 `<userData>/state` 下的包账本与引擎显式文件):生产里 main 在围栏外、fork 之前做完。
  // 在本进程装围栏的用例(network-egress 的 peer、engine-config-fence)须在装围栏前调它;start() 再调是空操作。
  const prepare = async () => {
    if (!installedMcp && (options.mcpCallLog || options.mcp)) {
      try { packagesStore(userData) }
      catch { await closePackagesStore(); packageStoreFixture(userData); mcpLedgerRoots.add(userData) }
      for (const [name, leaf] of Object.entries(definitions)) {
        if (installedPackages(userData).some(pkg => pkg.entries.some(item => item.entry.kind === "mcp" && item.hostName === name))) continue
        await seedInstalledPackage({ id: "mcp:" + name, kind: "mcp", name, leaf }, userData)
      }
      writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: userData }).tables), normalizeEngineConfigDocument)
      installedMcp = true
    }
    if (!options.ledgerOwnedElsewhere && fs.existsSync(layoutPaths(userData).packagesDb)) initializePackagesStore(userData, path.join(userData, "data"), console.warn)
  }
  const start = async (): Promise<Running> => {
    await prepare()

    for (const target of content.plugins) if (path.isAbsolute(target) && target !== ext) registerRuntimePluginFixture(target)
    await startCredentials() // T1:每一代 start 都随 start 消息带当刻的整表(围栏外 main 在场时经它)
    const { startEngine } = await import("../../ext/engine/engine-embed")
    let fetch: EngineFetch | undefined
    const password = `cp-${name}`
    const engine = await startEngine(
      buildEngineServerOptions({
        hostname: "127.0.0.1",
        port: 0,
        password,
        engineVersion: "test",
        databasePath: slot.databasePath,
        configDirectory: codepuppyBootstrap().paths.engineConfigDirectory,
        config: { content: JSON.stringify(content), file: injection.config.file },
        models: { ...(injection.models.file ? { file: injection.models.file } : {}), fetch: false },
        filewatcher: options.filewatcher ?? false,
        platform: process.platform,
      }),
      {
        onDispatch: (dispatch) => (fetch = withEngineAuthorization(dispatch, password)),
        packageManagerEnvironment: {},
        projectTrust: options.projectTrust ?? engineProjectTrust,
        ...(options.nativeSources
          ? { nativeSources: sidecarNativeSources(import("../../ext/src/plugin")) }
          : {}),
      },
    )
    const send = async (method: string, route: string, body?: unknown) => {
      const response = await fetch!(
        new Request(`http://codepuppy-sidecar.invalid${route}`, {
          method,
          headers: { "x-opencode-directory": encodeURIComponent(slot.projectDirectory), "content-type": "application/json" },
          ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        }),
      )
      const raw = await response.text()
      return { status: response.status, json: raw ? JSON.parse(raw) : undefined }
    }
    // Location 在第一次带目录的请求时才起,插件随之装载:轮询到 ext 与探针都装上
    const status = async (id: string) =>
      (((await send("GET", "/api/plugin")).json?.data ?? []) as Array<{ id: string; state: { status: string } }>).find((plugin) => plugin.id === id)?.state.status
    const ready = async () => (!withExt || (await status("codepuppy.ext")) === "active") && (await status("test.engine-probe")) === "active"
    for (let i = 0; i < 200 && !(await ready()); i++) await Bun.sleep(50)
    if (withExt && (await status("codepuppy.ext")) !== "active") throw new Error("the real ext is not active in the embedded engine")
    // 见 locationReadyListeners:引擎接上时与之后每个 Location 就绪时,收敛本台装的连接器,不等结果(生产 main 也不等)。进程里同一时刻只有
    // 一份包账本;它不是本台的(多台宿主的用例换过账本)就不收敛 —— main 只收敛自己的账本。
    let onLocationReady: (() => void) | undefined
    let converged: Running["converge"]
    const managed = Object.keys(definitions)
    if (managed.length) {
      const { createManagedMcpConvergence } = await import("../src/main/package-mcp-activation")
      const converge = createManagedMcpConvergence({
        root: () => globalRoot,
        awaitServer: async () => ({ url: engine.url, username: "opencode", password }),
        directory: () => slot.projectDirectory,
        userDataPath: () => userData,
        credentialsPublished: async () => {},
      })
      converged = converge
      onLocationReady = () => {
        try { packagesStore(userData) } catch { return }
        void converge(managed).catch(() => undefined)
      }
      locationReadyListeners.add(onLocationReady)
      onLocationReady()
    }
    return {
      send,
      fetch: (request) => fetch!(request),
      url: engine.url,
      authorization: engineAuthorization(password),
      close: () => {
        if (onLocationReady) locationReadyListeners.delete(onLocationReady)
        return engine.close()
      },
      ...(converged ? { converge: converged } : {}),
    }
  }
  return { prepare, start, reinject, slot, projectDirectory: slot.projectDirectory, userData, injection, explicit, content }
}

/** ext 的策略存储(数据根 / 账户 / 工作区与 registerPolicy 同一套);ext 模块在沙箱就位之后才装载。 */
export async function policyStore() {
  const { createToolPolicyStore, defaultPolicyBaseDir } = await import("../../ext/src/policy/resolver")
  const { policyWorkspace } = await import("../../ext/src/policy/index")
  return createToolPolicyStore({
    baseDir: defaultPolicyBaseDir(path.join(process.env.XDG_DATA_HOME!, "opencode")),
    account: () => tryCodePuppyBootstrap()?.policy.account ?? "anonymous",
    workspace: () => policyWorkspace(probe().ctx.location),
  })
}
