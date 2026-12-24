import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import { explicitConfigPath, engineModelsPath } from "../../../ext/host/main/engine-config-inputs"
export { explicitConfigPath, engineModelsPath } from "../../../ext/host/main/engine-config-inputs"
import { platformLimits } from "./platform-config"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// Main owns the G4 factory document, explicit user last-good, identity/behavior and models base.
// G4 loads before the explicit user layer and project configuration. Factory provider policies keep
// their earlier authority; user commands keep normal explicit-layer precedence. Sidecar reads only.
// A rejected edit retains the last-good file across restarts; main watches user/provider inputs.
import * as fs from "node:fs"
import * as path from "node:path"
import { homedir } from "node:os"
import { parse as parseJsonc, type ParseError } from "jsonc-parser"
import type { NormalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-shape"
import type { CodePuppyCredentials } from "@opencode/util/codepuppy-credentials"
import type { CloudAccessStateV1 } from "../../../ext/host/shared/cloud-native-bridge"
import { CLOUD_NATIVE_TOOLS } from "@opencode/schema/codepuppy-cloud-tools"
import { CODEPUPPY_BEHAVIOR_MD } from "../../../ext/host/main/codepuppy-behavior"
import { buildCodePuppyCapabilities, buildCodePuppyIdentity } from "../../../ext/host/main/codepuppy-identity"
import { computerUseEnabled } from "../../../ext/host/shared/computer-use-service"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { applyWebSearchDenies, CLOUD_WEB_SEARCH_TOOL_ID, LOCAL_WEB_SEARCH_TOOL_ID } from "../../../ext/host/main/cloud-web-search"
import { migrateEngineGlobalConfig } from "./engine-global-config"
import { environmentFromMutableRoot } from "../../../ext/host/main/codepuppy-environment"
import { tryCodePuppyBootstrap, type CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { applyPromptTakeover } from "../../../ext/src/codepuppy-prompts"
import { factorySkillPaths } from "../../../ext/src/factory-paths"
import { skillGenerationLiveDirs } from "../../../ext/src/gen-skill-paths"
import { CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } from "../../../ext/host/shared/codepuppy-config"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"
import { buildCodePuppyModelConfig, engineModelConfig, type CodePuppyModelConfig } from "../../../ext/host/main/codepuppy-models"
import { mergePackageEngineDocument, neutralizePackageMcp, packageEngineDocument } from "./packages-store/projections"
import { USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"

export const EXPLICIT_CONFIG_FILE = "user-last-good.jsonc"

export type ExplicitPolicy = { action: string; resource: string; effect: string }
export type ExplicitCommand = { template: string; description?: string; subagent?: boolean }
/** main 写进显式层的几样(都出自注入那一次计算)。 */
export type ExplicitLayer = { policies: ExplicitPolicy[]; commands: Record<string, ExplicitCommand>; skills: string[] }

const isRecord = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

/**
 * `#1724`(编排器裁决,DESIGN-plugin-helper-and-hub §10 方案 A):经包运行器启动的本地 MCP 第一次运行要先把包下载下来
 * (markitdown 经 uvx 约 100 MB,0.2.1 实测本机网络 166 s),默认 30 s 的握手时钟会先到,而且每次超时都杀掉下载重来。
 * 只放宽它们的 `timeout.startup`(目录 / 执行两段照旧);代价已接受:首次下载占着引擎的一个启动名额,真卡死的晚些报失败。
 */
export const RUNNER_FIRST_FETCH_STARTUP_MS = platformLimits.timeouts.runner_first_fetch_startup_ms
// #1760 §4.4: uvx/npx now prepare before any start permit and outside the handshake clock, so they keep the default handshake;
// the other runners keep this first-fetch allowance.
const PACKAGE_RUNNERS = new Set(["bunx", "pnpx"])
export function launchedByPackageRunner(config: { type?: unknown; command?: unknown }): boolean {
  return config.type === "local" && Array.isArray(config.command) && typeof config.command[0] === "string" && PACKAGE_RUNNERS.has(path.basename(config.command[0]))
}

/** Keep the existing first-fetch allowance on native stdio definitions. */
function withRunnerStartup(document: Record<string, unknown>): Record<string, unknown> {
  if (!isRecord(document.mcp) || !isRecord(document.mcp.servers)) return document
  return { ...document, mcp: { ...document.mcp, servers: Object.fromEntries(Object.entries(document.mcp.servers).map(([name, server]) => [name,
    isRecord(server) && server.transport === "stdio" && typeof server.command === "string" && PACKAGE_RUNNERS.has(path.basename(server.command)) && server.timeout === undefined
      ? { ...server, timeout: { startup: RUNNER_FIRST_FETCH_STARTUP_MS } } : server,
  ])) } }
}

/** The factory document stays in its own global layer; it never merges the user's truth. */
export function writeFactoryConfig(file: string, layer: ExplicitLayer, root: string) {
  const document: Record<string, unknown> = { $schema: "https://opencode.ai/config.json", ...(Object.keys(layer.commands).length ? { commands: layer.commands } : {}), skills: layer.skills, ...(layer.policies.length ? { policies: layer.policies } : {}) }
  writeAtomic(file, `${JSON.stringify(document, null, 2)}\n`)
}

function writeAtomic(file: string, text: string) {
  writeLayerFile(file, text)
}

function readUser(userConfig: string | undefined): string | undefined {
  if (!userConfig) return undefined
  try {
    return fs.readFileSync(userConfig, "utf8")
  } catch {
    return undefined
  }
}

/** Keep the last document the engine can actually load, including across a cold restart. */
export function writeUserEngineConfig(file: string, userConfig: string | undefined, normalize: NormalizeEngineConfigDocument, root: string, purpose: EnginePurpose = "interactive"): { userError?: string; diagnostics?: string[] } {
  const text = readUser(userConfig) ?? "{}"
  const errors: ParseError[] = []
  const user: unknown = parseJsonc(text, errors, { allowTrailingComma: true })
  if (errors.length || !isRecord(user)) return { userError: "Configuration is not a JSONC object" }
  const diagnostics: string[] = []
  const clean = { ...user }
  for (const [key, replacement] of [["agent", "agents"], ["command", "commands"]]) if (Object.hasOwn(clean, key!)) {
    const offset = text.indexOf('"' + key + '"')
    diagnostics.push(`${userConfig ?? "config.jsonc"} 第 ${text.slice(0, offset).split("\n").length} 行使用了旧写法 ${key}，请改为 ${replacement}`)
    delete clean[key!]
  }
  if (isRecord(clean.mcp)) {
    const legacy = Object.keys(clean.mcp).filter(key => !["servers", "timeout"].includes(key))
    for (const key of legacy) diagnostics.push(`${userConfig ?? "config.jsonc"} 第 ${text.slice(0, text.indexOf('"' + key + '"')).split("\n").length} 行使用了旧写法 mcp.${key}，请改为 mcp.servers.${key}`)
    clean.mcp = Object.fromEntries(Object.entries(clean.mcp).filter(([key]) => !legacy.includes(key)))
  }
  const rebased = JSON.stringify(clean).replace(/\{file:([^}]+)\}/g, (token, ref: string) => path.isAbsolute(ref) || ref.startsWith("~/") || !userConfig ? token : `{file:${path.resolve(path.dirname(userConfig), ref)}}`)
  const checked = normalize(rebased).check
  if (checked.status === "rejected") return { userError: checked.reason, ...(diagnostics.length ? { diagnostics } : {}) }
  const userDataPath = path.resolve(path.dirname(file), "../..")
  const installed = neutralizePackageMcp(packageEngineDocument(userDataPath, "global", purpose))
  const bootstrap = tryCodePuppyBootstrap()
  const models = buildCodePuppyModelConfig(userDataPath, bootstrap?.paths.userData === userDataPath ? { disabled: bootstrap.switches.modelsDisabled, baseURL: bootstrap.platform.modelProxyBaseURL, defaultModel: bootstrap.platform.defaultModelOverride } : {})
  const custom = models ? engineModelConfig(models).providers : {}
  const projected = mergePackageEngineDocument(JSON.parse(rebased) as Record<string, unknown>, { ...installed, ...(Object.keys(custom).some(key => key !== CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID) ? { providers: custom } : {}) })
  const governancePath = layoutPaths(userDataPath).governanceMaterialized
  const governance = fs.existsSync(governancePath) ? JSON.parse(fs.readFileSync(governancePath, "utf8")).document : undefined
  const governed = isRecord(governance) ? normalize(JSON.stringify(governance)).encoded : undefined
  const combined = governed ? mergePackageEngineDocument(governed, projected) : projected
  if (governed && Array.isArray(governed.permissions)) combined.permissions = [...(Array.isArray(projected.permissions) ? projected.permissions : []), ...governed.permissions]
  const timed = withRunnerStartup(combined)
  const next = JSON.stringify(timed) !== JSON.stringify(clean) || diagnostics.length ? JSON.stringify(timed, null, 2) + "\n" : text.replace(/\{file:([^}]+)\}/g, (token, ref: string) => path.isAbsolute(ref) || ref.startsWith("~/") || !userConfig ? token : `{file:${path.resolve(path.dirname(userConfig), ref)}}`)
  if (readUser(file) !== next) writeAtomic(file, next)
  return diagnostics.length ? { diagnostics } : {}
}

/** 本进程里在跑的显式文件监听(main:每代引擎一份)。 */
const runningWatches = new Set<() => void>()

/** Main watches user/provider directories across atomic replacements. Package commits call syncExplicitConfig after publishing the snapshot. */
export function watchExplicitSources(input: {
  file: string
  purpose?: EnginePurpose
  userFile: string
  normalize: NormalizeEngineConfigDocument
  root: string
  userConfig?: string
  layer: ExplicitLayer
  skills: () => string[]
  /** SPEC-computer-use BR-08:身份文件随包启停重写(其余能力事实是 fork 时的)。 */
  identity?: { file: string; render: () => string }
  log: (line: string) => void
}): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined
  let lastWritten = readUser(input.file)
  let lastIdentity = input.identity && readUser(input.identity.file)
  const refresh = () => {
    if (input.identity) {
      try {
        const text = input.identity.render()
        if (text !== lastIdentity) { writeLayerFile(input.identity.file, text); lastIdentity = text }
      } catch (error) {
        input.log(`[codepuppy] could not rewrite ${input.identity.file}: ${error instanceof Error ? error.message : String(error)}`)
      }
    }
    let userError: string | undefined
    try { const result = writeUserEngineConfig(input.userFile, input.userConfig, input.normalize, input.root, input.purpose); userError = result.userError; result.diagnostics?.forEach(input.log) } catch (error) { input.log(`[codepuppy] could not rewrite ${input.userFile}: ${error instanceof Error ? error.message : String(error)}`); return }
    if (userError) input.log(`[alpha-code#1667] ${input.userConfig} is not valid (${userError}); keeping the previous engine config`)
    const layer = { ...input.layer, skills: input.skills() }
    const next = JSON.stringify(layer)
    if (next === lastWritten) return
    try {
      writeFactoryConfig(input.file, layer, input.root)
      lastWritten = next
    } catch (error) {
      input.log(`[alpha-code#1667] could not rewrite ${input.file}: ${error instanceof Error ? error.message : String(error)}`)
    }
  }

  const schedule = () => {
    clearTimeout(timer)
    timer = setTimeout(refresh, 100)
  }
  const watchers: fs.FSWatcher[] = []
  const sources = [input.userConfig, layoutPaths(desktopUserDataPath()).customProviders].filter((file): file is string => !!file)
  for (const parent of new Set(sources.map(file => path.dirname(file)))) {
    try {
      const watcher = fs.watch(parent, (_event, name) => {
        if (name !== null && !sources.includes(path.resolve(parent, String(name)))) return
        schedule()
      })
      watcher.on("error", cause => input.log(`Stopped watching ${parent} for engine config inputs: ${cause.message}`))
      watchers.push(watcher)
    } catch (cause) {
      input.log(`Cannot watch ${parent}: ${cause instanceof Error ? cause.message : String(cause)}`)
    }
  }
  const sync = () => {
    clearTimeout(timer)
    refresh()
  }
  runningWatches.add(sync)
  return () => {
    runningWatches.delete(sync)
    clearTimeout(timer)
    watchers.forEach(watcher => watcher.close())
  }
}

/**
 * 请引擎重载之前(reload-coordinator 发出每一个重载请求的那一刻):在跑的监听立刻按盘上的输入重写显式文件,不等去抖。
 * 重载的 Location 读的就是这一份;要是重载先于去抖后的重写,引擎按上一份重建 Location,随后那次 config.updated 赶上它还在装载就丢了
 * —— main 刚装上 / 启用 / 停用的东西在引擎里迟迟不生效(SPEC-engine-config-fence BR-04)。没有在跑的监听 ⇒ 什么都不做。
 */
export function syncExplicitConfig(): void {
  for (const sync of runningWatches) sync()
}

/**
 * `#1667`(编排器裁决 2026-11-12):项目技能目录。2.x 把显式文件里**相对**的 `skills` 条目按会话所在的项目目录解析
 * (`packages/core/src/config/plugin/skill.ts` 的 `sources()`)并监听它,所以这一条让每个项目看到、也只看到自己的
 * `.codepuppy/skills`(ecosystem-import 把项目导入的技能放在那里),导入后不用重启。v1 由 ext 合并项目 `codepuppy.jsonc` 的
 * `skills.paths`,不看 consent(ext `project-config.ts` 的信任门只管 mcp 与 agent 的控制字段);2.x 的插件接口没有加技能目录的挂点。
 * 与 v1 的三处差别(已裁决接受):① 目录在、项目 `codepuppy.jsonc` 里没写注册,也会加载;② 项目在 `skills.paths` 里写的其它条目
 * 不生效;③ ext 的项目身份检查不适用 —— 软链照跟,会话位置是 HOME 时读 `~/.codepuppy/skills`。
 */
export const PROJECT_SKILLS_ENTRY = `./${PROJECT_HIDDEN_DIR}/skills`

/**
 * `#1667`(编排器裁决 r3 第 1 条):显式文件 `skills` 的唯一算法 —— 出厂技能目录(main 启动时算好、`#1698` 起在启动文档的
 * `skills.factoryDirs`)+ 快照列出的已启用技能目录+ 项目技能目录
 * (PROJECT_SKILLS_ENTRY)。main 在 fork 前算一次,main 的监听在翻代 / 新装 / 停用时再算(watchExplicitSources);两处都从同一份启动文档
 * 取出厂目录与当前环境根(SPEC-engine-config-fence BR-03)。
 */
export function explicitSkillDirs(factoryDirs: readonly string[], root: string): string[] {
  return [
    ...new Set([
      ...factorySkillPaths(factoryDirs),
      ...skillGenerationLiveDirs(root),
      PROJECT_SKILLS_ENTRY,
    ]),
  ]
}

// #857:Code Puppy 的模型治理生效时,注入的 provider 表已经描述了每一个可用的内置 provider / 模型。让 ModelsDev 落回随包快照,
// 第一次请求还要先解码并物化 6,132 条无关条目(签名打包矩阵里 2.8-6.1 s)。所以从**同一份**投影机械地物化一份最小的
// models.dev 底表,经 `start()` 的 `models.file` 交给引擎(`#1667`;v1 时代经 `OPENCODE_MODELS_PATH`)。投影里缺了某个已启用的
// 用户 / 文件 provider 时 governedModelsBase 返回 {}、不带就绪标记 —— 这时不给文件,保留保守的晚到屏障,而不是先露出半套。
// 空底表也必须不给:ModelsDev 把磁盘上的 `{}` 当作有值,会绕过随包快照。这里不读也不写任何 key 字段。
// CODEPUPPY_MODELS_DISABLE 仍是真逃生门:那时根本不进这里。
// (2026-07-23 为 v2 读侧另写 `OPENCODE_CONFIG_DIR/opencode.json(c)` 的半代次桥已随 `#1667` 删除,清点表 C4:只剩一个代次,
// 配置只写一份,就是上面的注入。)
type V1ProjectedModel = { name?: unknown }
type V1ProjectedProvider = {
  name?: unknown
  npm?: unknown
  api?: unknown
  options?: { baseURL?: unknown }
  models?: unknown
}

function governedModelsBase(config: { enabled_providers?: unknown; provider?: unknown }): Record<string, unknown> {
  const enabled = Array.isArray(config.enabled_providers)
    ? config.enabled_providers.filter((id): id is string => typeof id === "string")
    : []
  const providers = (config.provider ?? {}) as Record<string, V1ProjectedProvider>

  // An enabled id without a complete provider/model projection is a user/file-owned provider.
  // Do not publish the early marker for a partial set: the renderer will keep waiting for the
  // ordinary ConfigProvider commit, which has already merged those file sources.
  if (
    enabled.some((id) => {
      const item = providers[id]
      return !item || !item.models || typeof item.models !== "object" || Array.isArray(item.models)
    })
  )
    return {}

  const base: Record<string, unknown> = {}
  for (const id of enabled) {
    const item = providers[id]!
    const npm = typeof item.npm === "string" ? item.npm : undefined
    const api =
      typeof item.options?.baseURL === "string"
        ? item.options.baseURL
        : typeof item.api === "string"
          ? item.api
          : undefined
    const modelProvider = npm || api ? { ...(npm ? { npm } : {}), ...(api ? { api } : {}) } : undefined
    const models = Object.fromEntries(
      Object.entries(item.models as Record<string, V1ProjectedModel>).map(([modelID, model]) => [
        modelID,
        {
          id: modelID,
          name: typeof model.name === "string" ? model.name : modelID,
          release_date: "1970-01-01",
          attachment: false,
          reasoning: false,
          temperature: false,
          tool_call: false,
          limit: { context: 0, output: 0 },
          modalities: { input: [], output: [] },
          ...(modelProvider ? { provider: modelProvider } : {}),
        },
      ]),
    )
    base[id] = {
      id,
      name: typeof item.name === "string" ? item.name : id,
      env: [],
      ...(api ? { api } : {}),
      ...(npm ? { npm } : {}),
      models,
    }
  }
  base[CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID] = {
    id: CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID,
    name: "Code Puppy catalog readiness marker",
    env: [],
    models: {},
  }
  return base
}

export function materializeGovernedModelsBase(userDataPath: string, config: CodePuppyModelConfig): string | undefined {
  const dir = layoutPaths(userDataPath).engine
  const modelsPath = engineModelsPath(userDataPath)
  const base = governedModelsBase(config)
  if (!Object.keys(base).length) {
    fs.rmSync(modelsPath, { force: true })
    return undefined
  }
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 })
  writeLayerFile(modelsPath, `${JSON.stringify(base, null, 2)}\n`)
  return modelsPath
}

/** fork 前写出的引擎配置文件;`userError` = 用户的 codepuppy.jsonc 解析不了(只写了 Code Puppy 那一层,调用方照旧记一行)。 */
export type EngineConfigFiles = { explicitConfig: string; models?: string; userError?: string; diagnostics?: string[] }

/** 全新机器上 codepuppy.jsonc 的种子(与 0.2.6 注入写的同一份字节)。 */
const SEED_DOCUMENT = JSON.stringify({ $schema: "https://opencode.ai/config.json" }, null, 2)

/**
 * 只在 main 执行(DESIGN-engine-config-fence §4.4):codepuppy.jsonc 缺席且未置逃生阀(`userConfig` 缺席)时先写种子;再合成并原子写显式文件;
 * 有模型底表就写,没有(含 CODEPUPPY_MODELS_DISABLE、投影不全)就删掉上一代留下的 models.json —— 围栏内建不出它,所以 sidecar 以
 * 「文件在」判这一代有没有底表。任何 IO 错误原样抛(Node 的消息带路径与 errno,不带内容)。
 */
export function writeEngineConfigFiles(input: {
  purpose?: EnginePurpose
  userDataPath: string
  root: string
  configDirectory: string
  normalize: NormalizeEngineConfigDocument
  userConfig?: string
  layer: ExplicitLayer
  models: CodePuppyModelConfig | undefined
}): EngineConfigFiles {
  // 引擎配置目录 0700(模型底表与显式文件都在里面)。生产顺序里计划器先按 umask 预建了它(planConfigFence),mkdir 的 mode 不再起作用,
  // 所以建完再收一次权限(同 codepuppy-connection-store.ts 的写法)。
  const engineConfigDirectory = layoutPaths(input.userDataPath).engine
  fs.mkdirSync(engineConfigDirectory, { recursive: true, mode: 0o700 })
  fs.chmodSync(engineConfigDirectory, 0o700)
  if (input.userConfig !== undefined) {
    fs.mkdirSync(path.dirname(input.userConfig), { recursive: true, mode: 0o700 })
    if (!fs.existsSync(input.userConfig)) writeLayerFile(input.userConfig, SEED_DOCUMENT)
  }
  const explicitConfig = explicitConfigPath(input.userDataPath, input.purpose)
  const { userError, diagnostics } = writeUserEngineConfig(explicitConfig, input.userConfig, input.normalize, input.root, input.purpose)
  writeFactoryConfig(path.join(input.configDirectory, "opencode.jsonc"), input.layer, input.root)
  const models = input.models ? materializeGovernedModelsBase(input.userDataPath, input.models) : undefined
  if (!input.models) fs.rmSync(engineModelsPath(input.userDataPath), { force: true })
  return { explicitConfig, ...(models ? { models } : {}), ...(userError ? { userError } : {}), ...(diagnostics ? { diagnostics } : {}) }
}

/**
 * main 的 fork 前一步(server.ts;测试宿主同序调用):显式层的三样从这一代的启动文档算 —— 平台地址、默认模型覆盖、逃生开关、出厂技能目录
 * 与当前环境根都取文档里 main 已判好的值,与 sidecar 注入读的是同一份。policies = 模型投影的 provider 白名单(内联文档里那份是第二层),
 * commands = 出厂 /init、/review(提示词逃生门置位时不写),skills = explicitSkillDirs。写完返回监听要的输入(除 log)。
 */
export function writeEngineConfigForFork(
  bootstrap: CodePuppyBootstrap,
  /** #1897:云 MCP 凭据退役后本函数不再读凭据表;参数保留,调用方(fork 与各测试宿主)不变。 */
  _credentials: CodePuppyCredentials,
  normalize: NormalizeEngineConfigDocument,
  /** #1897(D-12):主进程的云能力就绪态;身份文件的云能力事实按它写,与平台 / 自带密钥模式无关。 */
  cloudAccess: CloudAccessStateV1 = "logged-out",
) {
  const root = bootstrap.paths.globalRoot
  const userConfig = bootstrap.paths.userConfig
  const factoryDirs = bootstrap.skills.factoryDirs
  const models = buildCodePuppyModelConfig(bootstrap.paths.userData, {
    baseURL: bootstrap.platform.modelProxyBaseURL,
    defaultModel: bootstrap.platform.defaultModelOverride,
    disabled: bootstrap.switches.modelsDisabled,
  })
  const layer: ExplicitLayer = { policies: models ? engineModelConfig(models).policies : [], commands: {}, skills: explicitSkillDirs(factoryDirs, layoutPaths(bootstrap.paths.userData).engine) }
  // 出厂 /init、/review 的模板来自 ext 的 applyPromptTakeover(同一份文字),写成 `commands` 条目;`review` 在子任务里跑(2.x 原生键 `subagent`)。
  if (!bootstrap.switches.promptRebrandDisabled) {
    const takeover: { command?: Record<string, { template: string; description?: string; subtask?: boolean }> } = {}
    applyPromptTakeover(takeover)
    layer.commands = Object.fromEntries(
      Object.entries(takeover.command ?? {}).map(([name, { subtask, ...command }]) => [name, { ...command, ...(subtask ? { subagent: true } : {}) }]),
    )
  }
  const environment = environmentFromMutableRoot(root)?.environment
  if (!environment) throw new Error("engine config migration: invalid environment root")
  migrateEngineGlobalConfig({ userData: bootstrap.paths.userData, globalRoot: root, config: bootstrap.paths.engineConfigDirectory, standalone: bootstrap.paths.standaloneConfigDirectory, home: homedir(), environment, factoryCommands: Object.keys(layer.commands) }, normalize)
  const cloudReady = cloudAccess === "ready"
  const denyProbe: Parameters<typeof applyWebSearchDenies>[0] = {}
  applyWebSearchDenies(denyProbe, { killSwitch: bootstrap.webSearch.killSwitch }, () => {})
  const denied = (tool: string) => denyProbe.permissions?.some(rule => rule.action === tool && rule.effect === "deny") === true
  // `#1897`(ADR-005 第 0 层):能力事实取自本轮模型工具表 —— 原生云工具恒注册,被拒的(kill-switch 下的 cloud_web_search)不列。
  // SPEC-computer-use BR-08:桌面操控随包包的启停在 fork 后也会变,所以身份文件按快照现算,包提交后由显式文件刷新重写(watch.identity)。
  const identity = bootstrap.switches.identityDisabled ? undefined : {
    file: layoutPaths(bootstrap.paths.userData).identity,
    render: () => buildCodePuppyIdentity(
      buildCodePuppyCapabilities({ localWebSearch: !denied(LOCAL_WEB_SEARCH_TOOL_ID), cloudWebSearch: !denied(CLOUD_WEB_SEARCH_TOOL_ID) && cloudReady, cloudAccess, computerUse: computerUseEnabled(readRuntimeSnapshot(root)) }),
      CLOUD_NATIVE_TOOLS.filter((name) => !denied(name)),
    ),
  }
  const instructions = [
    ...(identity ? [[identity.file, identity.render()]] : []),
    ...(!bootstrap.switches.behaviorDisabled ? [[layoutPaths(bootstrap.paths.userData).behavior, CODEPUPPY_BEHAVIOR_MD]] : []),
  ]
  for (const [name, body] of instructions) writeLayerFile(name!, body!)
  const legacyExplicit = path.join(bootstrap.paths.userData, USER_DATA_LAYOUT.engineConfig, "codepuppy-explicit.json")
  if (fs.existsSync(legacyExplicit)) fs.rmSync(legacyExplicit)
  const files = writeEngineConfigFiles({ purpose: bootstrap.purpose, userDataPath: bootstrap.paths.userData, root, normalize, configDirectory: bootstrap.paths.engineConfigDirectory, ...(userConfig ? { userConfig } : {}), layer, models })
  return {
    files,
    watch: { purpose: bootstrap.purpose, file: path.join(bootstrap.paths.engineConfigDirectory, "opencode.jsonc"), userFile: files.explicitConfig, normalize, root, ...(userConfig ? { userConfig } : {}), layer, skills: () => explicitSkillDirs(factoryDirs, layoutPaths(bootstrap.paths.userData).engine), ...(identity ? { identity } : {}) },
  }
}
