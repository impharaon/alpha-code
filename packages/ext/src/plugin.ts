import { NEUTRALIZED_MCP_SERVER, usersMcpNames } from "../host/main/mcp-default-deny"
import { declaredAddonCommands } from "../host/shared/extension-runtime-snapshot"
import { readRuntimeSnapshot, runtimeSnapshotCache } from "../host/shared/extension-runtime-snapshot-read"
import { registerExecutionPolicy, type ExecutionBinding } from "./policy/execution"
import { registerPackageHooks } from "./plugin-package-hooks"
import { registerPackageInvocations } from "./plugin-package-invocation"
import { registerWorkModels } from "./work-model"
import { createPackageLanguageServices, languageResultText, type LanguageFileResult } from "./plugin-package-language"
import { registerPackageStyles } from "./plugin-package-styles"
import { aliasPluginMcpTools } from "./plugin-package-tools"
import { DOCUMENT_PYTHON_HOST, documentHost, documentPythonEnvironmentFor } from "../../util/src/codepuppy-document"
import { bundledFirstPartyManifest, declaredFirstPartyBinding } from "../../core/src/mcp/codepuppy-first-party-mcp"
import { checkCodePuppyOfficeMcpSafety } from "../host/shared/office-advisories"
import { createCloudVideoTool } from "./video-understanding"
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs"
import { delimiter, dirname, join, resolve, sep } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import type { Plugin } from "@opencode/plugin"
import { codepuppyBootstrap, routePlatformUrl } from "../../util/src/codepuppy-bootstrap"
import { installedProgramFolders } from "./policy/install-approval"
import { registerPolicy } from "./policy/index"
import { registerUpstreamRehome } from "./upstream-rehome"
import {
  projectDirectoryIdentity,
  readProjectExtensionsConsent,
  requireCodePuppyGlobalRoot,
  withProjectDirectoryIdentity,
  type ProjectRoot,
} from "./project-config"
import { mergeProjectConfig } from "./project-config"
import { loadProjectPlugins, projectPluginContext, trackMcpNamespaces } from "./plugin-fanout"
import { applyPromptTakeover } from "./codepuppy-prompts"
import { applyFactoryDeny, factoryDeniedSkills } from "./factory-deny"
import { rebrandSystem } from "./prompt-rebrand"
import { currentPlatformRequestCredentialHeader } from "./platform-credential-header"
import { EXTERNAL_DIRECTORY_AGENTS, externalDirectoryRules, placeAfterBase } from "./external-directory-rule"
import { codePuppyWebSearchFailureOf, searchExa } from "./exa-websearch"
import { estimateRequestTokens, fitOutputBudget } from "./output-budget"
// REQ-157 `#1284`:alpha 送进模型上下文的每段字都在 context-injection.ts 登记并声明上限。import 本身就是
// 一道闸 —— 任何片段超限,登记簿在模块装载时抛出,ext 整个装不上(2.x 记该插件 failed,`#1665` I4 让 sidecar 不报 ready),
// 而不是悄悄截一段发出去。
import { PACKAGE_LANGUAGE_CONTEXT_ID, PACKAGE_LANGUAGE_RESULT_ID, renderInventory, renderWrapper } from "./context-injection"
import { assertWebSearchToolAllowed } from "./web-search-kill-switch"
import { createHubBridge, delegatePackageManagerShell, processParentPort, type HubBridge } from "./hub-bridge"
import { createHubTools, TIER_READ_ONLY_RESOURCES } from "./hub-tools"
import { TOOL_POLICY_DEFAULT } from "./policy/catalog"
import { createReloadScheduler, type ReloadScheduler } from "./reload-scheduler"
import { createCodePuppyTools } from "./codepuppy-tools"
import { agentSampling, applyAgents, applyProjectMcp, commandDefinitions, removeAgents } from "./engine-transforms"
import { postActivationTail } from "./post-activation-tail"
import type { AgentEditor } from "@opencode/plugin/promise/agent"
import type { ProviderEditor } from "@opencode/plugin/promise/provider"
import type { SkillEditor } from "@opencode/plugin/promise/skill"
import { allInstalledPluginSkills, allInstalledPluginPackages } from "./plugin-package-skills"
import { renderPluginText } from "@codepuppy/kernel"
import { Skill } from "../../schema/src/skill"
import { AbsolutePath } from "../../schema/src/schema"
import { enabledPluginBinDirectories, managedMcpAllowedHere, managedSkillAllowedHere, managedSkillIdentity } from "./package-scope"
import { modelFacts } from "./model-facts"
import { createComputerUseHooks } from "./computer-use-hooks"
import {
  documentSessionActive,
  publishedDocumentHost,
  recordDocumentPageView,
  registerDocumentPreview,
  registerDocumentTools,
} from "./document-register"
import { CLOUD_VISION_TOOL } from "./cloud-vision"
import { createCloudTools, subscribeCloudRuns } from "./cloud-tools"
import { createCloudVisionHooks } from "./cloud-vision-hooks"
import { createAttachmentReaderHooks } from "./attachment-reader-hooks"
import { createAgentMentionHooks } from "./agent-mention-hooks"
import { providerAllowList, providerAllowTail, refuseOutsideProviderAllowList } from "./provider-allow"
import { inProcessEngine } from "../host/main/in-process-engine"
import { PROJECT_HIDDEN_DIR } from "../host/shared/project-hidden-dir"
import { memoryContextSegment } from "./memory-context"
import { registerLocationView } from "./location-view"
import { awaitStop } from "./stopped-subagents"
import { documentPythonEnvironmentRequest } from "./document-python-request"

// ── `#1665` I2:进程级对象(定制中心桥 + 重载调度器)──────────────────────────────────────────────
// OpenCode 2 给**每个 Location** 各求值一次本模块(开工实测:两个目录 ⇒ 求值 2 次、setup 2 次;重载后再各 1 次;Node 下
// URL 还带递增的 `?__opencode_reload=`),没有一次与 sidecar 预载的 URL 是同一个模块记录。所以进程级对象挂在 globalThis 的
// 一个注册符号上:第一次求值创建,之后的求值直接复用 —— parentPort 上只挂一个监听,一条重载请求只入队一次。
// 监听仍在**模块求值时**挂上(sidecar 在 `start()` 之前预载本模块):main 只在 sidecar ready 那一刻重发排队的重载代际,
// 监听晚挂一步,那一批就丢了。
export const PROCESS_STATE_KEY = Symbol.for("codepuppy.ext.process")
export type ProcessState = { readonly hubBridge: HubBridge; readonly reloads: ReloadScheduler; readonly executionBindings: Map<string, ExecutionBinding>; readonly managedMcpNames: Map<string, Set<string>> }

export function processState(): ProcessState {
  const holder = globalThis as { [PROCESS_STATE_KEY]?: ProcessState }
  const existing = holder[PROCESS_STATE_KEY]
  if (existing) return existing
  const hubBridge = createHubBridge(processParentPort())
  const reloads = createReloadScheduler({
    // I1 第 3 条:进程内引擎只在 setup 之后取(预载那次求值早于 `start()`)—— 调度器每轮现取。
    engine: inProcessEngine,
    report: (report) => hubBridge.report(report),
    log: (line) => console.log(line),
    error: (line) => console.error(line),
  })
  hubBridge.onReloadRequest((message) =>
    reloads.request({ generation: message.generation, origin: message.origin, scope: message.scope, reason: message.reason, force: message.force === true }),
  )
  const state: ProcessState = { hubBridge, reloads, executionBindings: new Map(), managedMcpNames: new Map() }
  holder[PROCESS_STATE_KEY] = state
  return state
}
processState()

/** L5r:没有任何选择时 Code Puppy 定的本地 keyless 搜网供应商(2.x 内置 `opencode.websearch.exa`,不需要密钥)。 */
const DEFAULT_WEBSEARCH_PROVIDER = "exa"

/**
 * 会话事件:一轮执行结束了(成功 / 失败 / 被打断)⇒ 请调度器重判(它自己问引擎的 active,不信事件里的快照)。
 * 2.x 的引擎在 `session/execution.ts`(及 `execution/restart.ts` 的 Failed)发这三条(上游 `warming.ts` 订的也是它们);`session.idle` / `session.status`
 * 在 2.x 的事件清单里还登记着,但 core 里没有任何地方发 —— 订它们 = 调度器永远等不到"空闲了"(审计 R1 Blocker)。
 */
const RELOAD_POKE_EVENTS = ["session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"] as const

/** A skill root as written and as its canonical realpath (aliases such as /var → /private/var). */
function canonicalRoots(path: string): string[] {
  const root = resolve(path)
  try {
    return [...new Set([root, realpathSync(root)])]
  } catch {
    return [root]
  }
}
/** §4.1.1 source ②: this Location's `.codepuppy/skills`. */
const projectSkillRoots = (directory: string) => canonicalRoots(resolve(directory, PROJECT_HIDDEN_DIR, "skills"))
function withinAny(path: string, roots: readonly string[]): boolean {
  if (path.startsWith("skill://")) return false
  const candidates = [resolve(path)]
  try {
    candidates.push(realpathSync(path))
  } catch {}
  return candidates.some((candidate) => roots.some((root) => candidate.startsWith(root + sep)))
}

const log = (line: string) => console.log(line)
const error = (line: string) => console.error(line)
const describe = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause))

/**
 * Code Puppy 后端隔离扩展 —— OpenCode 2 的 promise 插件(清点表 P1:`default` 导出 `{ id, setup }`,
 * `packages/plugin/src/promise/plugin.ts`)。由 sidecar 注入配置的 `plugins` 以**目录**登记(入口 `dist/server.js`)。
 *
 * `setup` 每个 Location 跑一次。次序是冻结接口(I3):第一句 `registerPolicy(context)`,让 L4 的执行闸排在 ext 自己的钩子
 * 与项目插件扇出之前;最后一句 `seal()`,让链尾那一段排在所有改写之后。`registerPolicy` 之后任何会因项目数据失败的步骤
 * 都就地吞掉并记日志 —— `setup` reject 会撤掉本插件已挂的闸。
 */
export const CodePuppyExt: Plugin.Plugin = {
  id: "codepuppy.ext",
  async setup(context) {
    // `#1698`(DESIGN-upgrade-bootstrap-config §4.2 第 5 步、§4.3):第一步用本 bundle 的解析器读 sidecar 发布的启动文档 —— 没有、
    // 版本或形状不符 ⇒ 抛 ⇒ 本插件 failed ⇒ sidecar 拒报 ready。只读一份冻结的文档,不挂任何钩子,不改 I3 的挂钩次序。
    const bootstrap = codepuppyBootstrap()
    const seenMcp = processState().managedMcpNames.get(bootstrap.paths.globalRoot) ?? new Set<string>()
    processState().managedMcpNames.set(bootstrap.paths.globalRoot, seenMcp)
    for (const pkg of readRuntimeSnapshot(bootstrap.paths.globalRoot)?.packages ?? []) for (const item of pkg.entries) if (item.entry.kind === "mcp" && item.hostName) seenMcp.add(item.hostName)
    // SPEC-engine-config-fence BR-03:工具策略文档由 main 写 —— 有 parentPort 时桥给出 main 的写者(DESIGN-engine-config-fence §4.5)
    const policy = await registerPolicy(context, processState().hubBridge.unattended, processState().hubBridge.resolveInstallSubject, processState().hubBridge.toolPolicy, processState().hubBridge.network, processState().hubBridge.readWriteScope, () => processState().hubBridge.cloudAccess()?.host, processState().executionBindings, processState().hubBridge.packageFolders)
    const directory = context.location.directory
    const { hubBridge, reloads } = processState()
    const registration = {}
    reloads.register(directory, registration)
    const cleanups: Array<() => Promise<void> | void> = [policy.dispose, () => reloads.unregister(directory, registration), ...(bootstrap.network.egressProxy ? [hubBridge.network.watch(context)] : [])]
    const cleanup = async () => {
      for (const run of cleanups.splice(0).reverse()) {
        try {
          await run()
        } catch (cause) {
          error(`[@codepuppy/ext] cleanup failed: ${describe(cause)}`)
        }
      }
    }
    try {
      cleanups.push(await registerExecutionPolicy(context, processState().executionBindings))
      // #1994 §4.1.2:引擎自带的管理 / 资源工具移到 `codepuppy` namespace —— 排在 registerPolicy 的早期登记之后、seal 的包装之前(I3)。
      await registerUpstreamRehome(context)
      // REQ-157 `#1284`:装载回执 —— 登记簿在 import 时已按上限校验过;这里只在 VERBOSE 下把库存打出来。
      if (bootstrap.switches.extVerbose) log(`[@codepuppy/ext] context injections:\n${renderInventory()}`)
      // sidecar 初始化批次先复验 main 派生 root 的 canonical 身份;缺失、相对、退休根或 alias 都拒绝(环境错 = 结构性失败,让本插件 failed)。
      requireCodePuppyGlobalRoot(bootstrap.paths.globalRoot)
      // `#1698` R33:随包内容需要的工具 shell 输出只在这里逐项列出;每次建子进程时从文档派生,不写本进程环境。
      await context.shell.hook("create.before", (event) => {
        const document = documentPythonEnvironmentFor(context.location)
        if (document) event.env[DOCUMENT_PYTHON_HOST] = document.CODEPUPPY_DOCUMENT_HOST
        else delete event.env[DOCUMENT_PYTHON_HOST]
        event.env.CODEPUPPY_GLOBAL_DIR = codepuppyBootstrap().paths.globalRoot
        // I-05: each enabled plugin's bin/ is on PATH for this project's shell commands, after the inherited PATH so system commands retain precedence.
        const root = codepuppyBootstrap().paths.globalRoot
        const project = projectDirectoryIdentity(directory)
        const index = runtimeSnapshotCache().get(root)
        const bins = enabledPluginBinDirectories(allInstalledPluginPackages(root, index), index?.allowSet, project.status === "project" ? project.directory : undefined,
          (path) => { try { return statSync(path).isDirectory() } catch { return false } })
        // What was installed in a folder on no PATH of the user is found too, by the next command and in every chat.
        for (const folder of installedProgramFolders()) if (!bins.includes(folder)) bins.push(folder)
        const pathKey = Object.keys(event.env).find((key) => key.toUpperCase() === "PATH") ?? "PATH"
        if (bins.length) event.env[pathKey] = [...(event.env[pathKey] ? [event.env[pathKey]] : []), ...bins].join(delimiter)
      })
      // The prepared-Shell seam exists only in the engine build (scripts/build-engine.ts, drift fails that build);
      // an engine loaded from source keeps its original Shell spawn.
      const shell = context.shell as typeof context.shell & Partial<Parameters<typeof delegatePackageManagerShell>[0]>
      if (process.platform === "darwin" && processParentPort() && typeof shell.delegatePreparedShell === "function") {
        const { planPackageManagerExecution, packageManagerExecutionSource } = await import("../engine/package-manager-plan")
        await delegatePackageManagerShell(shell as Parameters<typeof delegatePackageManagerShell>[0], hubBridge, {
          plan: (input) => planPackageManagerExecution({
            ...input,
            manager: "homebrew",
            // The shell starts with its physical working directory as PWD (design §10 C-2).
            cwd: canonicalRoots(input.cwd).at(-1)!,
            env: Object.fromEntries(Object.entries(process.env).filter((entry): entry is [string, string] => entry[1] !== undefined)),
            addons: declaredAddonCommands(readRuntimeSnapshot(codepuppyBootstrap().paths.globalRoot)),
          }),
          source: packageManagerExecutionSource,
        })
      }
      const projectRootFor = (target: string): ProjectRoot | null => {
        const identity = projectDirectoryIdentity(target)
        return identity.status === "project" ? identity : null
      }
      const project = projectRootFor(directory)
      const skillAllowed = (skill: { path: string }, index = runtimeSnapshotCache().get(bootstrap.paths.globalRoot)) => {
        const managed = managedSkillIdentity(skill.path, bootstrap.paths.globalRoot, index)
        return !managed || managedSkillAllowedHere(managed, index?.allowSet, projectRootFor(directory)?.directory)
      }

      // #1700:本 Location 的项目文档里停用(`disable: true`)的助手;由下面的 agent.transform 写,排在 post 段之后的 agent 尾巴移除它们。
      let disabledAgents = new Set<string>()
      const agentRegistered = (agentID: string) =>
        context.agent.get({ agentID }).then(
          (response) => (response as { data?: unknown }).data !== undefined,
          () => false,
        )

      // `#1419`(REQ-228):看不了图的模型 —— 图片送云端识图,模型可按编号 / 路径追问。登记簿按本 Location 建
      // (#223 R7 的纪律);能力真源是引擎目录里的模型(modelFacts);转写正文跨重启缓存在插件存储里。
      // #1897:识图经主进程(就绪态 + 原生 `cloud_vision`),所以建在工具表之前,原生识图工具与其余云工具同处注册。
      const vision = createCloudVisionHooks({
        directory,
        documentPageView: (sessionID, view) => recordDocumentPageView(context.location, sessionID, view),
        isVideoFrames: async (tool) => {
          const facts = await policy.factsFor(tool)
          return facts?.identity.source === "mcp" && facts.authority.kind === "codepuppy-bundled" && facts.identity.origin === "codepuppy-video" && facts.identity.name === "frames"
        },
        // 目录查不到(或查询失败)⇒ undefined ⇒ 按看不了图处理(基线 §2-B 第 6 条)。
        seesImages: (model) =>
          modelFacts(context, model).then(
            (facts) => facts.image,
            () => undefined,
          ),
        storage: { get: (key) => context.storage.get(key), set: (key, value) => context.storage.set(key, value) },
        bridge: hubBridge,
        error,
      })

      // #1897(AC-02 R2):视频理解是恒在的原生工具;随包视频服务的 `understand` 核验通过后交出本机准备、从工具表移除
      // (核验用的工具事实在下方视频变换登记前取到)。
      let videoFacts: Awaited<ReturnType<typeof policy.videoToolFacts>> | undefined
      const cloudVideo = createCloudVideoTool({
        directory,
        bridge: hubBridge,
        verified: (tool) => {
          const facts = videoFacts?.(tool as never)
          return (
            facts?.identity.source === "mcp" &&
            facts.identity.origin === "codepuppy-video" &&
            facts.identity.name === "understand" &&
            facts.authority.kind === "codepuppy-bundled"
          )
        },
      })
      // ── 工具表(P8)──────────────────────────────────────────────────────────────────────────
      await context.tool.transform((editor) => {
        for (const tool of createCodePuppyTools({ context, reloads, bridge: hubBridge }))
          editor.add(tool)
        for (const tool of createHubTools(hubBridge, context, policy.askInstall)) editor.add(tool)
        // #1897(ADR-055):原生云工具;识图由识图钩子提供(用本会话的图片登记簿),视频理解见下方的视频变换。
        for (const tool of createCloudTools(hubBridge, context, vision.imageGenerated)) editor.add(tool)
        editor.add(vision.tool())
        editor.add(cloudVideo.tool)
        for (const tool of editor.list()) {
          const stage = tool.id === "shell" ? "generate" : tool.id === "read" || tool.id === CLOUD_VISION_TOOL ? "inspect" : undefined
          if (!stage) continue
          editor.update(tool.id, (entry) => {
            const execute = entry.execute
            entry.execute = async (value, toolContext) => {
              if (!documentSessionActive(context.location, toolContext.sessionID)) return execute(value, toolContext)
              const title = stage === "generate" ? "生成" : "检查"
              await toolContext.progress({ title, codepuppyDocumentStage: stage })
              const result = await execute(value, { ...toolContext, progress: (update) => toolContext.progress({ ...update, title, codepuppyDocumentStage: stage }) })
              return { ...result, metadata: { ...result.metadata, title, codepuppyDocumentStage: stage } }
            }
          })
        }
      })

      // #1897:云能力就绪态向 main 现取一次(不等它:main 在 sidecar 接上时也会推,之后变化再推);云任务回流投进发起会话。
      if (hubBridge.available) void hubBridge.refreshCloudAccess().catch(() => undefined)
      const releaseCloudRuns = subscribeCloudRuns(context, hubBridge)
      cleanups.push(releaseCloudRuns)
      const packageHooks = await registerPackageHooks(context, { root: bootstrap.paths.globalRoot, projectRoot: () => projectRootFor(directory)?.directory, log: error, policy, unattended: hubBridge.unattended, counts: hubBridge.suggestionCounts })
      const releasePackageSessions = hubBridge.onPackageSession(message => packageHooks.receiveSession(message))
      cleanups.push(async () => { releasePackageSessions(); await packageHooks.dispose() })
      const packageInvocations = await registerPackageInvocations(context, { root: bootstrap.paths.globalRoot, projectRoot: () => projectRootFor(directory)?.directory, policy, log: error, hooks: packageHooks, counts: hubBridge.suggestionCounts })
      // After the package agents, whose calls it sees as well.
      await registerWorkModels(context, { counts: hubBridge.suggestionCounts, ownPackageModel: packageInvocations.ownModel })
      cleanups.push(() => packageInvocations.dispose())
      // Design §4.11 / S-02: package language servers start lazily from real file tool calls and app preview opens.
      const languages = createPackageLanguageServices({ root: bootstrap.paths.globalRoot, directory, projectRoot: () => projectRootFor(directory)?.directory, report: status => hubBridge.languageStatus(status), log: error })
      const previewDiagnostics = new Map<string, LanguageFileResult>()
      const releaseLanguageOpens = hubBridge.onLanguageOpen(message => {
        // The app may name the project by another path to the same real directory.
        if ((projectRootFor(message.projectRoot)?.directory ?? message.projectRoot) !== (projectRootFor(directory)?.directory ?? directory)) return
        void languages.sync(fileURLToPath(message.fileUri)).then(results => {
          for (const result of results) previewDiagnostics.set(result.status.entryId + "\0" + result.file, result)
        }, cause => error(`[@codepuppy/ext] package language preview failed: ${describe(cause)}`))
      })
      cleanups.push(async () => { releaseLanguageOpens(); previewDiagnostics.clear(); await languages.dispose() })
      videoFacts = await policy.videoToolFacts()
      await context.tool.transform(cloudVideo.transform)

      // `#1553`(REQ-236 §2.6)/ I11':暂存附件 ⇒ 本次请求里换成读取指令;逐服务状态取本 Location 的 MCP 列表。
      const attachments = createAttachmentReaderHooks({
        directory,
        mcpStatus: async () =>
          Object.fromEntries((await context.mcp.list()).data.map((server) => [server.name, { status: server.status.status }])),
        error,
        // DESIGN-v033 §4.11.2 (#1960): the attachments it recognises become this session's staged set, which masking trusts.
        stage: policy.stagedAttachments.stage,
      })

      // `#1669` R17:从 @ 菜单点名的助手 ⇒ 用户消息后面追加派发指令(0.1.26 的 synthetic 那一句);点名从会话存下的消息现读。
      const mentions = createAgentMentionHooks({
        storedMessages: (sessionID) => context.session.context({ sessionID }),
        error,
      })

      // SPEC-computer-use BR-06:看不了图的模型调随包桌面操控时默认不截图(会话所选模型,缺省时取默认模型;查不到 ⇒ 不改)。
      const computerUse = createComputerUseHooks({
        facts: (tool) => policy.factsFor(tool),
        seesImages: async (sessionID) => {
          const session = await context.session.get({ sessionID: sessionID as never }).catch(() => undefined)
          const model = session?.model ?? (await context.model.default().catch(() => undefined))?.data
          return model ? (await modelFacts(context, model).catch(() => undefined))?.image : undefined
        },
      })

      // ── 执行钩子(P7)────────────────────────────────────────────────────────────────────────
      await context.tool.hook("execute.before", async (event) => {
        // #223 R3→R5 / L5r / ADR-046 D3:web search 逃生开关 —— 抛出即拒掉这次调用(2.x 只有 execute.before 允许失败,抛出被
        // 转成 Tool.Error,只结束这一次调用)。命中面:原生 `cloud_web_search`、2.x 内置的 `websearch` 与按名字认出的第三方搜网工具。
        // 理由与边界见 web-search-kill-switch.ts。
        assertWebSearchToolAllowed(event.tool, bootstrap)
        await computerUse.beforeExecute(event)
        // #1700 AC-04:派发项目里停用、引擎里也确实已经没有的助手 —— 引擎只会说 `Unknown agent`,这里说明它是被停用的。
        // 按最终状态判(Codex R1/1 M1):尾巴还没放上去时它还在,照常派发。
        const agent = (event.input as { agent?: unknown } | undefined)?.agent
        if (event.tool === "subagent" && typeof agent === "string" && disabledAgents.has(agent) && !(await agentRegistered(agent)))
          throw new Error(`Agent "${agent}" is disabled in this project (${PROJECT_HIDDEN_DIR}/codepuppy.jsonc sets "disable": true)`)
      })
      await context.tool.hook("execute.after", async (event) => {
        if (event.status !== "completed" || !["read", "edit", "write", "patch"].includes(event.tool)) return
        const input = event.input as { path?: unknown } | undefined
        // `patch` names its files on the result's metadata only (OpenCode 2.6.7); a deleted file has nothing left to check.
        const patched = (event.result.metadata as { files?: Array<{ file?: unknown; status?: unknown }> } | undefined)?.files
        const files = event.tool === "patch" ? (patched ?? []).flatMap(item => typeof item.file === "string" && item.status !== "deleted" ? [item.file] : []) : typeof input?.path === "string" ? [input.path] : []
        try {
          const blocks = (await Promise.all(files.map(file => languages.sync(file)))).flat().map(result => renderWrapper(PACKAGE_LANGUAGE_RESULT_ID, languageResultText(result)))
          if (!blocks.length) return
          const content = event.result.content
          event.result = { ...event.result, content: typeof content === "string" ? [content, ...blocks].join("\n\n") : [...(content ?? []), ...blocks.map(text => ({ type: "text" as const, text }))] }
        } catch (cause) {
          error(`[@codepuppy/ext] package language diagnostics skipped: ${describe(cause)}`)
        }
      })
      await context.tool.hook("execute.after", (event) => {
        if (event.status === "error") {
          // `#1449` / `#1445`(#1662 parity):Code Puppy 的 exa 供应商(exa-websearch.ts)抛出的具名结局,被 2.x 的 websearch 工具包成了
          // 通用的「Unable to search the web for …」;这里换回 0.1.26 的那句话(或供应商原文)。只认那个类型,不看文案。
          // 429 时供应商抛的是引擎认得出的 HttpClientError(random 才会换同伴),具名结局在它的 cause 里 —— 沿 cause 链找。
          const cause = event.tool === "websearch" ? codePuppyWebSearchFailureOf((event.error as { error?: unknown }).error) : undefined
          if (cause) (event.error as { message: string }).message = cause.message
          // `#1702`:2.x 的 webfetch 把任何失败都包成「Unable to fetch <url>」,真正的原因是它的内层错误;交回那句原因
          // (0.1.26 落库的原文,如「Request timed out」)。按工具与内层 Error 认,不看文案;没有内层原因时保持原样。
          const inner = event.tool === "webfetch" ? (event.error as { error?: unknown }).error : undefined
          if (inner instanceof Error && inner.message) (event.error as { message: string }).message = inner.message
          return
        }
      })

      // ── 请求组装(P3 / P4 / P5 / P6)─────────────────────────────────────────────────────────
      // 同一个回调挂在四条组装模型请求的钩子上:主循环(context)、压缩(compaction)、无工具生成(generate)、起标题(title)。
      // 2.x 这四种请求各走自己的钩子、互不经过(`session/model-request.ts`)—— v1 里 ext 的钩子每次 LLM 调用都跑,少挂一条
      // = 那种请求带着原样的图 / 暂存附件 JSON / 未转写的系统提示词、在平台节点上照发 max tokens(审计 R1 Major;title 编排器裁决)。
      // 入参取四者的公共部分(`SessionRequest`:sessionID / model / system / messages / options);回调不读 tools / result,
      // agent 只在带它的三条(context / compaction / generate)上读,给助手的采样参数用(#1700)。
      const rebrandWarned = new Set<string>()
      const assembleRequest = async (
        event: Omit<Parameters<Parameters<typeof context.session.hook<"title">>[1]>[0], "result">,
        call?: { readonly signal: AbortSignal },
      ) => {
        // REQ-062 T1(路线A,ADR-015):系统提示词品牌转写 —— 精选子串对;失败 = 上游原样(外观级退化),绝不伤及请求。
        if (!bootstrap.switches.promptRebrandDisabled) {
          try {
            const r = rebrandSystem(event.system.map((part) => part.text))
            if (r.changed) event.system.splice(0, event.system.length, ...event.system.map((part, index) => ({ ...part, text: r.system[index]! })))
            for (const w of r.warnings) {
              if (rebrandWarned.has(w)) continue
              rebrandWarned.add(w)
              console.warn(`[@codepuppy/ext] prompt-rebrand: ${w}`)
            }
          } catch (cause) {
            error(`[@codepuppy/ext] prompt-rebrand failed: ${describe(cause)}`)
          }
        }
        // `#1419`:登记簿重建、审核拒绝结果的替换;看不了图 ⇒ 图换成转写块并追加一段登记过的说明(绝不抛)。
        await vision.context(event, call?.signal)
        // I11':暂存附件部件换成登记过的读取指令(绝不抛)。
        await attachments.context(event)
        // #1700 BR-04:助手自己的 temperature / top_p —— 引擎把它们存在 agent 的 `request.body`(项目助手由 applyAgents 写,用户全局配置里的
        // v1 助手由引擎自己的迁移写),发请求时不读(upstream-probes/agent-request.test.ts)。模型不支持温度就不带温度;起标题的请求没有 agent,不补。
        const agentID = (event as { agent?: string }).agent
        if (agentID !== undefined) {
          try {
            const [agent, facts] = await Promise.all([context.agent.get({ agentID }), modelFacts(context, event.model)])
            Object.assign(event.options, agentSampling(agent.data?.request.body, facts.temperature))
          } catch (cause) {
            error(`[@codepuppy/ext] agent sampling skipped: ${describe(cause)}`)
          }
        }
        // `#1669` R17:点名过助手的用户消息后面追加登记过的派发指令(绝不抛)。
        await mentions.context(event)
      }
      await context.session.hook("context", (event, call) => awaitStop(event, call.signal))
      await context.session.hook("context", (event) => {
        if (bootstrap.network.egressProxy) processState().hubBridge.network.context(context.location.directory, event)
      })
      for (const name of ["context", "compaction", "generate", "title"] as const) await context.session.hook(name, assembleRequest)
      await context.session.hook("context", event => {
        for (const result of previewDiagnostics.values()) event.system.push({ type: "text", text: renderWrapper(PACKAGE_LANGUAGE_CONTEXT_ID, languageResultText(result)) })
        previewDiagnostics.clear()
      })
      // ADR-045:本项目的长期记忆,每次请求现读 main 渲染的文件(memory-context.ts);一键关在启动文档 `memory.injectDisabled`。
      if (!bootstrap.memory?.injectDisabled)
        await context.session.hook("context", event => {
          const segment = memoryContextSegment(bootstrap.paths.globalRoot, directory)
          if (segment) event.system.push({ type: "text", text: segment })
        })
      // S-10: the agent prompts ext itself injected (applyPromptTakeover), by agent, with their exact bytes. An output style
      // that drops default coding instructions replaces only these and the engine's marked fallback. Registered after request
      // assembly, so the style body is sent as its source wrote it.
      const ownPrompts = new Map<string, string>()
      const packageStyles = await registerPackageStyles(context, { root: bootstrap.paths.globalRoot, projectRoot: () => projectRootFor(directory)?.directory, ownPrompts: () => ownPrompts, log: error })
      cleanups.push(() => packageStyles.dispose())
      // `#1896`(AC-01,设计 §5 第 5 项):输出上限按目录的真实上限、且不越过剩余窗口(output-budget.ts),只改这一次请求。
      // 平台与直连同一条规则:引擎已按剩余窗口收窄的值原样;没收窄而目录上限高于引擎的 256000 时,向上贴近剩余窗口。
      // 自定义节点(目录没有输出上限)与起标题 / generate(引擎不给值)不动。登记在请求组装、诊断与输出风格之后:
      // 它们往 system 追加的文字也算进这次的输入估算。
      const fitOutput = async (event: Parameters<typeof assembleRequest>[0]) => {
        try {
          const facts = await modelFacts(context, event.model)
          const next = fitOutputBudget({
            limit: facts.limit,
            current: event.options.maxTokens,
            estimatedInputTokens: estimateRequestTokens(event),
          })
          if (next !== undefined) event.options.maxTokens = next
        } catch (cause) {
          error(`[@codepuppy/ext] output cap skipped: ${describe(cause)}`)
        }
      }
      for (const name of ["context", "compaction", "generate", "title"] as const) await context.session.hook(name, fitOutput)
      await context.session.hook("context", async event => {
        const servers = allInstalledPluginPackages(bootstrap.paths.globalRoot).flatMap(installed => installed.description.entries.flatMap(entry => {
          const hostName = installed.hostNames[entry.id]
          return entry.kind === "mcp" && hostName && installed.settings ? [{ hostName, sourceName: entry.sourceName, packageId: installed.settings.packageId }] : []
        }))
        policy.registerModelToolAliases(aliasPluginMcpTools(event.tools, await context.tool.list(), servers))
      })
      // REQ-236 `#1562`:平台代理节点的凭据每次请求现读,续期热应用不必重启引擎;读不到就抛,请求不发出。
      // 写在 http.request:2.x 的路由层在 model.request 之后才按 apiKey 写 Authorization(packages/ai/src/route/auth.ts),
      // 那里加的头会被注入的占位 apiKey 盖掉;http.request 拿到的是鉴权之后、即将发出的请求(#1662 parity B4)。
      await context.session.hook("http.request", async (event) => {
        const authorization = await currentPlatformRequestCredentialHeader({
          requestURL: event.request.url, platform: bootstrap.platform, signal: event.request.signal,
        })
        if (!authorization) return
        event.request.headers.set("authorization", authorization)
        const url = routePlatformUrl(event.request.url, bootstrap.platform.modelProxyBaseURL, bootstrap.platform.directModelProxyBaseURL, bootstrap.platform.routeRef)
        if (url !== event.request.url) event.request = new Request(url, event.request)
      })
      // `#1662`:供应商白名单 · 请求这一道 —— 注入的放行集合之外的供应商,请求在发出之前拒掉(provider-allow.ts)。
      await context.session.hook("model.request", (event) => refuseOutsideProviderAllowList(event, providerAllowList()))

      // ── 配置域(C10 / L3r / M3)────────────────────────────────────────────────────────────
      // 项目 `.codepuppy/codepuppy.jsonc` + 出厂禁项 + 提示词接管,算成一份 v1 形状的小对象(既有纯函数),再按域翻译。
      // 每次 transform 重跑时现读(项目文件被改过之后,重载即生效)。读不了 ⇒ 记日志、不加(项目数据不让 setup 失败)。
      // #2000 item 21: what the last notice said is withheld; the notice is written when that changes, not on every re-read.
      let withheldNoticed: string | undefined
      const extConfig = () => {
        const cfg: Record<string, unknown> = {}
        let withheld: string | undefined
        try {
          if (project) {
            const present = withProjectDirectoryIdentity(project, (root) => existsSync(join(root, "codepuppy.jsonc")))
            if (!present.ok) error(`[@codepuppy/ext] project config refused: ${present.reason}`)
            else if (present.value) {
              // 信任门:项目自带可执行物(mcp、agent 的控制字段)只在项目已 consent 时加载。
              const trustExecutable = readProjectExtensionsConsent(project)
              const configRead = withProjectDirectoryIdentity(project, (root) => readFileSync(join(root, "codepuppy.jsonc"), "utf8"))
              if (trustExecutable === null) error("[@codepuppy/ext] project config refused: project alpha root identity drifted")
              else if (!configRead.ok) error(`[@codepuppy/ext] project config refused: ${configRead.reason}`)
              else {
                const { added, gatedExecutable } = mergeProjectConfig(cfg, configRead.value, { trustExecutable, directory: project.directory })
                if (gatedExecutable.length) withheld = gatedExecutable.join(", ")
                if (bootstrap.switches.extVerbose && added.length) log(`[@codepuppy/ext] project config merged: ${added.join(", ")}`)
              }
            }
          }
          // REQ-067:上游默认禁项零明文 —— 名单是本包的常量(`#1698` R7);禁用由下面的 skill / permission 钩子执行。
          applyFactoryDeny(cfg)
          // REQ-062 T3/T6:alpha 内容层接管(general/explore/docs prompt),置于项目合并之后 ⇒ 项目同名让位。
          // 出厂 /init 与 /review 不在这里注册(编排器裁决 2026-11-09):L5 用同一个纯函数把它们写进主进程的内联配置文档,
          // 由上游 `opencode.config.command` 实现模板文法与 `review` 的子任务语义 —— 插件的 CommandEditor 给不了这两样。
          ownPrompts.clear()
          if (!bootstrap.switches.promptRebrandDisabled)
            for (const applied of applyPromptTakeover(cfg).applied) {
              if (applied.startsWith("command.")) delete (cfg.command as Record<string, unknown>)[applied.slice("command.".length)]
              const agent = /^agent\.(.+)\.prompt$/.exec(applied)?.[1]
              if (agent) ownPrompts.set(agent, (cfg.agent as Record<string, { prompt: string }>)[agent]!.prompt)
            }
        } catch (cause) {
          error(`[@codepuppy/ext] project config failed: ${describe(cause)}`)
        }
        if (withheld !== undefined && withheld !== withheldNoticed)
          log(`[@codepuppy/ext] project has UNTRUSTED executable extensions (${withheld}) — not loaded until consent: ${directory}`)
        withheldNoticed = withheld
        return cfg
      }

      // #2000 F2: the document Python environment is asked for once, outside the synchronous transform (document-python-request.ts).
      const documentRegistered = Promise.withResolvers<boolean>()
      const requestPythonEnvironment = documentPythonEnvironmentRequest({
        registered: documentRegistered.promise,
        resolve: () => documentHost().pythonEnvironment(context.location),
        reload: () => context.mcp.reload(),
        error,
        describe,
      })
      await context.mcp.transform((editor) => {
        // DESIGN-v033 §4.9.3 (#1963): which servers this transform redefined, how long it took and which IPC it awaited.
        // Names and milliseconds only — definitions are compared in memory and never logged.
        const started = performance.now()
        const definitions = () => {
          try {
            return new Map(Array.from(editor.list(), ([name, config]) => [name, JSON.stringify(config)] as const))
          } catch {
            return undefined
          }
        }
        const before = definitions()
        try {
          const projectMcp = new Set(applyProjectMcp(editor, extConfig().mcp, error))
          // I-11(design v9 §4.4「收口」):受管全局 MCP 开不开只看允许集,排在所有配置文档之后。读不到 ⇒ 非云、非项目 MCP 全停。
          // One snapshot index for the whole pass, so ownership and membership come from the same revision.
          const snapshot = runtimeSnapshotCache().get(bootstrap.paths.globalRoot)
          const owned = new Set(snapshot?.packagesList.flatMap(pkg => pkg.entries.flatMap(item => item.entry.kind === "mcp" && item.hostName ? [item.hostName] : [])))
          for (const name of owned) seenMcp.add(name)
          const allowSet = snapshot?.allowSet
          // 原生端用户自己写的连接器归用户,同名的包停用或被隔离都不连带停掉它;读不到快照时仍与别的一样全停。
          const usersOwn = usersMcpNames(bootstrap.ownConnectors?.inUserConfig ? bootstrap.paths.userConfig : undefined)
          const isNeutral = (config: { type: string; url?: string }) => config.type === NEUTRALIZED_MCP_SERVER.type && config.url === NEUTRALIZED_MCP_SERVER.url
          const managed = new Set([...(allowSet?.mcp.map((entry) => entry.name) ?? []), ...(allowSet?.scoped.filter(entry => entry.kind === "mcp").map(entry => entry.name) ?? [])])
          // #1994 R1: a package the snapshot still lists but whose entry the reader isolated keeps its servers stopped (main
          // still projects them); with an isolated package whose entries cannot be read, so does any server a package owned
          // earlier in this process. A project's own server, and one an accepted package owns, keep their owner.
          const withheld = (name: string) => !owned.has(name) && !usersOwn.has(name) && (snapshot?.withheldMcp.has(name) === true || (snapshot?.withheldUnnamed === true && seenMcp.has(name)))
          for (const [name, config] of editor.list()) {
            // A Location rebuild replays the process's launch image. Only retire our old
            // neutral placeholder; a later user-authored definition keeps its own owner.
            if (snapshot && seenMcp.has(name) && !owned.has(name) && isNeutral(config) && config.disabled === true) {
              editor.remove(name)
              continue
            }
            if (projectMcp.has(name)) continue
            if (withheld(name)) {
              editor.update(name, (config) => void (config.disabled = true))
              continue
            }
            // Under the name of one the user switched off, a package may have been told to point nowhere.
            if (allowSet && (!managed.has(name) || (usersOwn.has(name) && !isNeutral(config)))) continue
            const disabled = !managedMcpAllowedHere(name, allowSet, projectRootFor(directory)?.directory)
            editor.update(name, (config) => {
              // Main publishes real definitions only after the credential acknowledgement.
              config.disabled = isNeutral(config) || disabled
            })
          }
          for (const [name, config] of editor.list()) {
            if (config.type !== "local" || config.disabled === true || !bootstrap.paths.officeMcpManifest) continue
            const previous = config.environment?.[DOCUMENT_PYTHON_HOST] ? documentPythonEnvironmentFor(context.location) : undefined
            // #2000: only the Office servers take the document Python setting; any other bundled server (video) keeps its bundled
            // definition, or the engine no longer knows it and starts it in every folder.
            // #2000 item 21: the declaration file is decoded once per file version, not on every rebuild.
            if (declaredFirstPartyBinding(name, config, bootstrap.paths.officeMcpManifest, readFileSync, previous, bootstrap.launchers, bundledFirstPartyManifest)?.office !== true) continue
            const resources = dirname(dirname(bootstrap.paths.officeMcpManifest))
            if (!checkCodePuppyOfficeMcpSafety(name, config as unknown as Record<string, unknown>, context.location.directory, resources, previous).ok) continue
            const environment = documentPythonEnvironmentFor(context.location)
            if (!environment) {
              requestPythonEnvironment()
              continue
            }
            editor.update(name, (entry) => { if (entry.type === "local") entry.environment = { ...entry.environment, ...environment } })
          }
        } catch (cause) {
          error(`[@codepuppy/ext] project MCP merge failed: ${describe(cause)}`)
        } finally {
          const after = definitions()
          const servers = before && after ? [...new Set([...before.keys(), ...after.keys()])].filter((name) => before.get(name) !== after.get(name)).toSorted() : []
          log(`[@codepuppy/ext] mcp.transform ${JSON.stringify({ servers, durationMs: Math.round(performance.now() - started) })}`)
        }
      })
      await context.agent.transform((editor) => {
        try {
          disabledAgents = new Set(applyAgents(editor, extConfig().agent, log).disabled)
        } catch (cause) {
          error(`[@codepuppy/ext] agent transform failed: ${describe(cause)}`)
        }
      })
      await context.command.transform((editor) => {
        try {
          for (const definition of commandDefinitions(extConfig().command, context.session, error)) editor.add(definition)
        } catch (cause) {
          error(`[@codepuppy/ext] command transform failed: ${describe(cause)}`)
        }
      })
      // L5r(ADR-035 / ADR-046):本地 keyless 搜网由 Code Puppy 选供应商 —— 没有任何选择时定为 exa(keyless,v1 的本地腿之一),
      // 不让上游第一次搜网时弹它自己的「允许 OpenCode 搜网 / 选供应商」表单。用户配置的 `websearch` 由排在 ext 之后的
      // `opencode.config.websearch` 应用,照样优先;kill-switch 由上面的 execute.before 拒,与这里的选择无关。
      await context.websearch.transform((editor) => {
        if (editor.default.get() === undefined) editor.default.set(DEFAULT_WEBSEARCH_PROVIDER)
        // `#1449` / `#1445`(#1662 parity):同一个 id 顶替上游的 exa 供应商(注册表按 id 存,后加的覆盖)—— 只改响应怎么交给模型,
        // 选哪个供应商仍是上面这一句与用户配置。理由与措辞见 exa-websearch.ts。
        editor.add({
          id: DEFAULT_WEBSEARCH_PROVIDER,
          name: "Exa",
          execute: async (input, { signal }) => {
            const connection = await context.integration.connection.active(DEFAULT_WEBSEARCH_PROVIDER)
            const credential = connection ? await context.integration.connection.resolve(connection) : undefined
            return searchExa({ query: input.query, key: credential?.type === "key" ? credential.key : undefined, signal })
          },
        })
      })
      // REQ-236 §2.2 R2(`#1662` parity):全部批准 / 请求审批读写工作区外先问,插在引擎底座之后、配置规则之前 —— 用户自己的
      // `external_directory` 规则照 v1 胜出,只读档的拒绝仍在最后。理由与白名单见 external-directory-rule.ts。
      // 变换在激活时注册,任何一轮(包括 `/goal` 经 session.synthetic 起的第一轮,`#1662` r6)之前就在,不等某个钩子。引擎每次重建
      // agent 表都按注册顺序重跑全部变换,OpenCode 的配置 agent 插件排在外部插件之后(packages/core/src/plugin/internal.ts 的 post),
      // 所以这里跑的时候 codepuppy-ask 还没建出来:editor.update 按引擎底座(Agent.Info.default,配置插件自己建它时的同一个起点)先建出它,
      // 配置插件随后照常把顶层规则与它自己的字段加在后面 —— 顺序仍是「底座 → 这里 → 配置」。codepuppy-ask 由注入无条件写进配置
      // (ui-mac codepuppy-config-injection.ts 2d),ext 只随这份注入装载,不会多出一个配置里没有的 agent。
      await context.agent.transform((editor) => {
        const rules = externalDirectoryRules(bootstrap.paths.globalRoot, bootstrap.skills.factoryDirs)
        for (const id of EXTERNAL_DIRECTORY_AGENTS)
          editor.update(id as never, (agent) => {
            if (!placeAfterBase(id, agent.permissions as never, rules))
              error(`[@codepuppy/ext] ${id}: the engine's base rules changed shape; external_directory ask appended (user rules cannot relax it)`)
          })
        // BR-01 / BR-10(SPEC-plugin-helper-and-hub v5):全部批准档同请求审批 / 只读档一样在档位伪动作上点名助手的只读查找与状态
        // (那两档写在 ui-mac codepuppy-config-injection.ts;build 是引擎自己的 agent,经这里插在底座之后),上一版留下的「始终允许」
        // 记录换绑之后它们也不回到询问(policy/catalog.ts)。安装 / 制作不在其列,照旧每档都问。
        // #1897:`codepuppy_access` 与免费的云状态查询同一张名单(TIER_READ_ONLY_RESOURCES)。
        const hubReads = TIER_READ_ONLY_RESOURCES.map((resource) => ({ action: TOOL_POLICY_DEFAULT, resource, effect: "allow" as const }))
        editor.update("build" as never, (agent) => {
          if (!placeAfterBase("build", agent.permissions as never, hubReads))
            error(`[@codepuppy/ext] build: the engine's base rules changed shape; hub read-only waiver appended`)
        })
      })
      // REQ-067 / #1522:出厂禁用的技能 —— 从技能目录里拿掉(上游内置的那些在 ext 之前注册),并在权限评估里一律 deny
      // (覆盖之后才由配置目录装进来的同名技能)。
      await context.skill.transform((editor) => {
        for (const id of factoryDeniedSkills()) editor.remove(id)
      })
      await context.permission.hook("evaluate", async (event) => {
        if (event.action === "skill" && event.resources.some((id) => factoryDeniedSkills().includes(id)))
          event.effect = "deny"
        if (event.action === "skill") {
          const skills = (await context.skill.list()).data
          if (skills.some((skill) => event.resources.includes(skill.id) && !skillAllowed(skill))) event.effect = "deny"
        }
      })

      // ── 会话事件(P12):状态变了 ⇒ 调度器重判 ───────────────────────────────────────────────
      const events = new AbortController()
      cleanups.push(() => events.abort())
      void (async () => {
        for await (const event of context.event.subscribe({ types: ["filesystem.changed"], signal: events.signal })) await languages.refresh(event.data.file)
      })().catch((cause) => {
        if (!events.signal.aborted) error(`[@codepuppy/ext] file change subscription ended: ${describe(cause)}`)
      })
      // 会话删掉 ⇒ 识图登记簿与本会话的生图记录一起清掉(导入可以复用已删会话的 id,不能继承它的记录)。
      void (async () => {
        for await (const event of context.event.subscribe({ types: ["session.deleted"], signal: events.signal })) vision.sessionDeleted(event.data.sessionID)
      })().catch((cause) => {
        if (!events.signal.aborted) error(`[@codepuppy/ext] session deletion subscription ended: ${describe(cause)}`)
      })
      void (async () => {
        for await (const event of context.event.subscribe({ types: [...RELOAD_POKE_EVENTS], signal: events.signal })) {
          if (bootstrap.switches.extVerbose) log(`[@codepuppy/ext] event: ${event.type}`)
          reloads.poke()
        }
      })().catch((cause) => {
        if (!events.signal.aborted) error(`[@codepuppy/ext] event subscription ended: ${describe(cause)}`)
      })

      // #2000 D2:桌面打开着这个目录时续一份租约,引擎的空闲清理就不收走它。
      await registerLocationView(context).catch((cause) => error(`[@codepuppy/ext] folder view lease not registered: ${describe(cause)}`))

      // #1761 的生产调用者(#1760):本进程一个经桥的文档宿主,本 Location 按 main 的启动文档投影登记;缺投影(没有文档资源的构建)
      // 时不登记,文档工具如实报未登记。失败只记一行,不撤掉已挂的闸。
      try {
        const documents = bootstrap.documents
        if (documents && bootstrap.sidecarGeneration !== undefined) {
          const published = publishedDocumentHost(hubBridge, bootstrap.sidecarGeneration)
          cleanups.push(
            await registerDocumentTools(context, {
              host: published.host,
              chromium: published.chromium,
              sidecarGeneration: bootstrap.sidecarGeneration,
              manifest: { schemaVersion: 1, files: documents.libreoffice },
              resources: { python: documents.python, assets: documents.assets, templates: documents.templates, documentRuntimeRoot: documents.documentRuntimeRoot, verify: documents.verify, render: documents.render, recalculate: documents.recalculate },
            }),
          )
          documentRegistered.resolve(true)
          await registerDocumentPreview(context, documents)
        }
      } catch (cause) {
        error(`[@codepuppy/ext] document tools not registered: ${describe(cause)}`)
      } finally {
        documentRegistered.resolve(false)
      }

      // ── 项目插件扇出(P10):`.codepuppy/plugins/*.js`,信任门之后才加载;它们的钩子排在 ext 自己的之后、seal 之前;
      //    它们只许动自己注册的工具:同名 add、改 / 删别人的工具 ⇒ 拒绝(ADR-041,projectPluginContext)──
      try {
        const consent = project ? readProjectExtensionsConsent(project) : false
        if (consent === null) error("[@codepuppy/ext] project plugin fan-out refused: project alpha root identity drifted")
        else {
          const mcpNamespaceTaken = consent ? await trackMcpNamespaces(context.mcp) : () => false
          cleanups.push(
            ...(await loadProjectPlugins(project?.root ?? "", (plugin) => projectPluginContext(context, error, mcpNamespaceTaken, plugin), consent, {
              verifyIdentity: () => !!project && withProjectDirectoryIdentity(project, () => true).ok,
              existsSync,
              readdirSync,
              importModule: (url) => import(url),
              pathToFileURL: (path) => pathToFileURL(path).href,
              join,
              log,
              error,
            })),
          )
        }
      } catch (cause) {
        error(`[@codepuppy/ext] project plugin fan-out failed: ${describe(cause)}`)
      }

      // `#1662`:供应商白名单 · 清单这一道 —— 配置文件里的供应商由排在外部插件之后激活的 opencode.config.provider 加进来,
      // 所以变换等这一批激活结束才登记,之后每次插件重新激活都重新放到最后(provider-allow.ts)。
      const providerTail = new AbortController()
      cleanups.push(() => providerTail.abort())
      const activePlugins = async () => (((await context.plugin.list()) as { data?: Array<{ id?: string }> }).data ?? []).map((plugin) => String(plugin.id))
      // #1700(Codex R1/1 M1):项目停用的助手同样等这一批激活结束才移除 —— 早了会被 post 段的配置层按默认(全放行)重建。
      const agentTail = postActivationTail<AgentEditor>({
        transform: (callback) => context.agent.transform(callback),
        apply: (editor) => { removeAgents(editor, disabledAgents); packageInvocations.transformAgents(editor) },
        activePlugins,
        log,
        unplaced: "project agents with disable: true stay registered",
        signal: providerTail.signal,
      })
      void agentTail.settle().catch((cause) => error(`[@codepuppy/ext] disabled project agents not removed: ${describe(cause)}`))
      const skillTail = postActivationTail<SkillEditor>({
        transform: (callback) => context.skill.transform(callback),
        apply: (editor) => {
          // DESIGN-desktop-sole-authority-and-ux §4.1.1 (#1994): a skill reaches the model only from one of three sources —
          // ① an enabled, untripped package skill in scope here (added below from the snapshot index), ② this Location's
          // project `.codepuppy/skills`, ③ a remote MCP skill (ADR-054). ③ never sits in this local registry: the engine
          // serves it through its bound remote (core skill.ts `Remote`), and a local entry of the same ID would shadow it —
          // so a local skill that calls itself `skill://mcp-*` is no exception. Anything else the engine registered —
          // upstream built-in `skill://*`, inherited `.claude` / `.agents` skills, package files the engine found on its
          // own — is removed; nothing is reported back as a native source. Code Puppy's own factory skills (the explicit
          // layer's `skills.factoryDirs`, shipped with the app) are not a native source and stay.
          const index = runtimeSnapshotCache().get(bootstrap.paths.globalRoot)
          const localRoots = [...projectSkillRoots(directory), ...bootstrap.skills.factoryDirs.filter(Boolean).flatMap(canonicalRoots)]
          for (const skill of editor.list()) if (!withinAny(skill.path, localRoots)) editor.remove(skill.id)
          for (const skill of allInstalledPluginSkills(bootstrap.paths.globalRoot, index)) {
            if (!skillAllowed(skill, index)) continue
            // Native directory ids may also occupy the managed key; keep their registrations intact.
            const id = editor.get(skill.key) ? skill.key + "/" + skill.entry.id : skill.key
            editor.add({ id: Skill.ID.make(id), name: Skill.Name.make(skill.name), path: AbsolutePath.make(skill.path),
              ...(typeof skill.entry.display.shortDescription === "string" ? { description: skill.entry.display.shortDescription } : {}),
              autoinvoke: skill.entry.invocation.implicitInvocation && skill.entry.invocation.paths.length === 0,
              content: renderPluginText(skill.entry.instruction, { pluginRoot: skill.pluginRoot, skillDir: skill.directory, projectDir: directory, pluginData: skill.pluginData, resolveOption: skill.resolveOption }),
            })
          }
        },
        activePlugins,
        log,
        unplaced: "managed skills remain subject to the permission membership check",
        signal: providerTail.signal,
      })
      void skillTail.settle().catch((cause) => error(`[@codepuppy/ext] package skill scope tail not placed: ${describe(cause)}`))
      const tail = providerAllowTail({
        transform: (callback) => context.provider.transform(callback),
        activePlugins,
        allowed: providerAllowList,
        log,
        signal: providerTail.signal,
      })
      void tail.settle().catch((cause) => error(`[@codepuppy/ext] provider allow list not placed: ${describe(cause)}`))
      const timeoutTail = postActivationTail<ProviderEditor>({
        transform: (callback) => context.provider.transform(callback),
        apply: (editor) => {
          if (!bootstrap.modelTimeouts) return
          for (const record of editor.list()) editor.update(record.provider.id, (provider) => {
            provider.settings ??= {}
            provider.settings.headerTimeout ??= bootstrap.modelTimeouts!.headersMs
            provider.settings.chunkTimeout ??= bootstrap.modelTimeouts!.chunkMs
          })
        },
        activePlugins, log, signal: providerTail.signal,
        unplaced: "model timeout defaults were not applied",
      })
      void timeoutTail.settle().catch((cause) => error(`[@codepuppy/ext] model timeout defaults not placed: ${describe(cause)}`))
      void (async () => {
        for await (const _ of context.event.subscribe({ types: ["plugin.updated"], signal: providerTail.signal })) {
          await Promise.all([tail.place(), timeoutTail.place(), agentTail.place(), skillTail.place()])
          // #366: behind the tier's configured rules, which the same activation may have loaded anew.
          await policy
            .rulesLast()
            .catch((cause) => error(`[@codepuppy/ext] approval rules not placed anew: ${describe(cause)}`))
        }
      })().catch((cause) => {
        if (!providerTail.signal.aborted) error(`[@codepuppy/ext] plugin event subscription ended: ${describe(cause)}`)
      })
    } catch (cause) {
      await cleanup()
      throw cause
    }

    await policy.seal()
    // DESIGN-v033-core-reliability §4.6:同一时刻告诉调度器这个 Location 就绪了(冷启动挂起的凭据恢复在这里放行)。
    reloads.ready(directory, registration)
    hubBridge.locationReady(directory)
    return cleanup
  },
}

export default CodePuppyExt
