// north-star:codepuppy-owned — Code Puppy 自有文件,住在上游包目录里(ADR-043)。
//
// 启动文档 `CodePuppyBootstrap`(DESIGN-upgrade-bootstrap-config §4.1):Code Puppy 主进程交给 sidecar、ext 与引擎里 Code Puppy 代码的
// 决定,每代 sidecar 一份、只在内存里。main 构建,sidecar 解析并发布,其余只读。每个 bundle(sidecar、ext、引擎)各自编进一份本模块,
// 第一次读时用自己的解析器校验已发布的对象 —— 两份不同提交构建出的 bundle 混在一起,形状或版本不同就在第一次读时失败。
// 本文件会进 ext bundle 与 sidecar 的 import 闭包;路线文件只在请求边界读,不带写盘点。
//
// 字段按迁移键组落地(design §9):G1 —— 路径与通道;G2 —— 平台、云、网络;G3 —— 开关与引擎设置。
// 唯一读环境的地方是无文档宿主的兼容入口 `codepuppyEngineSettings`(仓内 CLI 宿主、core 单测;sidecar 里文档先于引擎发布,到不了)。
import path from "node:path"
import { readFileSync } from "node:fs"
import type { PinnedFiles } from "./codepuppy-pinned-files.js"
import type { LauncherEnvironment } from "./codepuppy-connector-launch.js"

export const CODEPUPPY_BOOTSTRAP_VERSION = 3

export type EngineStoragePaths = {
  dataHome: string
  cacheHome: string
  stateHome: string
  data: string
  cache: string
  state: string
  database: string
  config: string
}

/** 一代 sidecar 一份;结构化克隆可传(只有字符串、数字、布尔、数组、普通对象);可选键缺席时省略,不写 undefined。 */
export type CodePuppyBootstrap = {
  v: 3
  purpose: "interactive" | "automation"
  paths: {
    /** 绝对路径(原 StartCommand.userDataPath) */
    userData: string
    /** 当前环境 mutable root 的 canonical 绝对路径(原 CODEPUPPY_GLOBAL_DIR) */
    globalRoot: string
    /** Main-owned extension projection; sidecar never opens the package database. */
    runtimeSnapshot?: string
    /** 当前环境 codepuppy.jsonc;缺席 = 逃生阀 CODEPUPPY_JSONC_TRUTH_DISABLE / CODEPUPPY_LEGACY_INSTALL_ROOT 置位 */
    userConfig?: string
    initialDirectory: string
    /** 绝对路径,或 ":memory:" */
    database: string
    /** 交给 start() 的 config.directory */
    engineConfigDirectory: string
    engineStorage: EngineStoragePaths
    standaloneConfigDirectory: string
    /** ext 插件目录;缺席 ⇒ 不装 ext ⇒ sidecar 拒报 ready */
    extPlugin?: string
    /** 与 extPlugin 同在同缺 */
    extBundledManifest?: string
    officeMcpManifest: string
  }
  /** 缺席 ⇒ 跳过 disabled-override 注入 */
  registryChannel?: "stable" | "preview" | "dev"
  engine: {
    /** start() 的 models.fetch */
    modelsFetch: false
    /** start() 的 fs.filewatcher,也是 core 项目级文件监听的开关 */
    filewatcher: boolean
  }
  platform: {
    /** 平台模型凭据文件的引用,不是凭据 */
    credentialRef: `{file:${string}}`
    modelProxyBaseURL?: CredentialFreeUrl
    directModelProxyBaseURL?: CredentialFreeUrl
    routeRef?: `{file:${string}}`
    /** 非空的模型 id;缺席 = 没导出(用目录默认)。空串就是没导出 */
    defaultModelOverride?: string
  }
  /**
   * 治理云 MCP 的定义。ADR-055(`#1897`)后桌面 main 不再写它:云能力改走 ext 原生工具,这一段只留给 ADR-041 修订段原样保留的
   * MCP 铸造路径与上游 `core/src/mcp/client.ts` 的读法(两者在它缺席时休眠)。
   */
  cloudMcp?: {
    directUrl?: CredentialFreeUrl
    /** 配置里那一条 MCP 的名字 */
    name: string
    /** 带凭据通道的完整定义;认证只在 header 的引用里 */
    definition: {
      type: "remote"
      url: CredentialFreeUrl
      headers: { Authorization: `Bearer {file:${string}}` }
      oauth: false
      codemode: false
    }
  }
  webSearch: { killSwitch: boolean }
  /** 出厂技能目录(绝对路径,可空):main 启动时出厂技能对账的结果 */
  skills: { factoryDirs: string[] }
  /** /^acct:[0-9a-f]{64}$/;缺席 ⇒ 分区 "anonymous" */
  policy: { account?: string }
  /** 正的安全整数毫秒;缺席 ⇒ 300000 */
  permission: { askTimeoutMs?: number }
  /** /^http:\/\/127\.0\.0\.1:\d{1,5}$/;只在 darwin 在场 */
  network: { egressProxy?: string }
  switches: {
    modelsDisabled: boolean
    identityDisabled: boolean
    behaviorDisabled: boolean
    promptRebrandDisabled: boolean
    automationDisabled: boolean
    readonlyDisabled: boolean
    ecosystemInherit: boolean
    extVerbose: boolean
  }
  /** main 的本代 sidecar 代号(非负安全整数),各窄消息与回执按它认代;缺席 = 不是桌面宿主(仓内 CLI、单测) */
  sidecarGeneration?: number
  /** #1761 §4.8 的文档资源投影:main 从随包资源与已校验固定文件清单解析;缺席 = 本构建没有可用的文档资源 */
  documents?: DocumentBootstrap
  /** #1760 §4.3 的本代启动器描述(main 唯一构建);缺席 = 不是桌面宿主,两类运行器不接管 */
  launchers?: LauncherEnvironment
  modelTimeouts?: { headersMs: number; chunkMs: number }
  /** ADR-045 §4 的一键关(CODEPUPPY_MEMORY_INJECT_DISABLE / ALPHA_MEMORY_INJECT_DISABLE):在场 ⇒ ext 不把长期记忆带进对话;缺席 = 带 */
  memory?: { injectDisabled: true }
  /**
   * 用户自己的远程连接器写在哪里。在场(原生端)⇒ 就写在 `paths.userConfig` 那份文件里,没有第二份真源,围栏内也写不了那份文件;
   * 缺席(0.3.x)⇒ 真源是 main 的 `mcp-servers/<env>.json`,那份文件里的远程条目不算(`#1381`)。
   */
  ownConnectors?: { inUserConfig: true }
}

export type DocumentBootstrap = {
  python: string
  assets: string
  templates: string
  documentRuntimeRoot: string
  verify: string
  render: string
  recalculate: string
  /** 已校验清单中的 LibreOffice 条目,文档准备验证只认这些 pin */
  libreoffice: PinnedFiles["files"]
}

/** 审批无人应答的期限缺省(ADR-038):300 s。 */
export const ASK_TIMEOUT_MS_DEFAULT = 300_000

/** 被当作「开」的写法(去掉首尾空白、转小写之后比较)。 */
const ON_SPELLINGS = new Set(["1", "true", "yes", "on"])

/**
 * Code Puppy 读的每一个开关型环境变量的**唯一**判法(owner 2026-11-13:新方案不考虑旧版本的写法):未设或空串 ⇒ `undefined`(没设,
 * 由读方取缺省);去掉首尾空白、转小写后是 `1` / `true` / `yes` / `on` ⇒ `true`;其余任何写法 ⇒ `false`。
 */
export function exportedFlag(value: string | undefined): boolean | undefined {
  if (value === undefined || value === "") return undefined
  return ON_SPELLINGS.has(value.trim().toLowerCase())
}

/**
 * 无文档宿主的兼容入口(design §4.3、§10 R13):引擎侧两项今天由用户环境可调的设置,只有这一个读法。
 * 有文档 ⇒ 读文档(环境参数被忽略);无文档(仓内 CLI 宿主、core 单测)⇒ 逐字沿用今天的环境判法。
 */
export function codepuppyEngineSettings(env: Record<string, string | undefined> = process.env): {
  /** 文档:permission.askTimeoutMs ?? 300000。无文档:CODEPUPPY_PERMISSION_ASK_TIMEOUT_MS 为正整数则取之,否则 300000。 */
  askTimeoutMs: number
  /** 文档:engine.filewatcher。无文档:OPENCODE_EXPERIMENTAL_FILEWATCHER 按 exportedFlag 判,没设即关。 */
  projectWatch: boolean
} {
  const document = tryCodePuppyBootstrap()
  if (document) return { askTimeoutMs: document.permission.askTimeoutMs ?? ASK_TIMEOUT_MS_DEFAULT, projectWatch: document.engine.filewatcher }
  // 以下两段逐字是迁移前 core 的判法(packages/core/src/permission.ts 的 askTimeoutMs、core/src/filesystem/codepuppy-project-watch.ts)
  const raw = env["CODEPUPPY_PERMISSION_ASK_TIMEOUT_MS"]
  const parsed = raw === undefined || raw === "" ? Number.NaN : Number(raw)
  return {
    askTimeoutMs: Number.isInteger(parsed) && parsed > 0 ? parsed : ASK_TIMEOUT_MS_DEFAULT,
    projectWatch: exportedFlag(env[PROJECT_WATCH_ENV]) ?? false,
  }
}

/** 无文档宿主里项目文件监听的开关名(main 设缺省值 "true",owner 决定 B12)。 */
export const PROJECT_WATCH_ENV = "OPENCODE_EXPERIMENTAL_FILEWATCHER"

/**
 * 无凭据 URL:WHATWG `URL` 能解析;协议 https,或 http 且主机是 127.0.0.1 / localhost / [::1];username、password 为空;
 * search 与 hash 为空(整段查询串与片段都不允许,不按参数名猜哪个是凭据)。路径段不检查。
 */
export type CredentialFreeUrl = string & { readonly __credentialFree: unique symbol }

export function isCredentialFreeUrl(value: string): value is CredentialFreeUrl {
  if (!URL.canParse(value)) return false
  const url = new URL(value)
  const local = url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname)
  if (url.protocol !== "https:" && !local) return false
  return url.username === "" && url.password === "" && url.search === "" && url.hash === "" && !/[?#]/.test(value)
}

const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]"])
const FILE_REF = /^\{file:[^}]+\}$/
const BEARER_FILE_REF = /^Bearer \{file:[^}]+\}$/
const ACCOUNT = /^acct:[0-9a-f]{64}$/
const EGRESS_PROXY = /^http:\/\/127\.0\.0\.1:\d{1,5}$/

export type CodePuppyBootstrapErrorReason = "invalid" | "version" | "unpublished" | "republished"

export class CodePuppyBootstrapError extends Error {
  override readonly name = "CodePuppyBootstrapError"
  /** `path` = 出错字段的点路径;消息里不带值。 */
  constructor(
    readonly reason: CodePuppyBootstrapErrorReason,
    readonly path?: string,
  ) {
    super(path === undefined ? `Code Puppy bootstrap document: ${reason}` : `Code Puppy bootstrap document: ${reason} at ${path}`)
  }
}

const KEY = Symbol.for("codepuppy.bootstrap")
const slot = globalThis as unknown as Record<symbol, unknown>

/** 严格解析:多键、缺必填键、类型或格式不符 ⇒ "invalid"(带 path);v !== CODEPUPPY_BOOTSTRAP_VERSION ⇒ "version"。返回深冻结的副本。 */
export function parseCodePuppyBootstrap(value: unknown): CodePuppyBootstrap {
  const root = record(value, "")
  if (root.v !== CODEPUPPY_BOOTSTRAP_VERSION) throw new CodePuppyBootstrapError("version", "v")
  only(root, ["v", "purpose", "paths", "registryChannel", "engine", "platform", "cloudMcp", "webSearch", "skills", "policy", "permission", "network", "switches", "sidecarGeneration", "documents", "launchers", "modelTimeouts", "memory", "ownConnectors"], "")
  const paths = record(root.paths, "paths")
  only(paths, ["userData", "globalRoot", "runtimeSnapshot", "userConfig", "initialDirectory", "database", "engineConfigDirectory", "engineStorage", "standaloneConfigDirectory", "extPlugin", "extBundledManifest", "officeMcpManifest"], "paths")
  const storage = record(paths.engineStorage, "paths.engineStorage")
  const storageKeys = ["dataHome", "cacheHome", "stateHome", "data", "cache", "state", "database", "config"] as const
  only(storage, storageKeys, "paths.engineStorage")
  const engineStorage = Object.fromEntries(storageKeys.map(key => [key, key === "database" && storage[key] === ":memory:" ? ":memory:" : absolute(storage[key], `paths.engineStorage.${key}`)])) as EngineStoragePaths
  if (paths.database !== engineStorage.database) throw new CodePuppyBootstrapError("invalid", "paths.database")
  if (paths.engineConfigDirectory !== engineStorage.config) throw new CodePuppyBootstrapError("invalid", "paths.engineConfigDirectory")
  const extPlugin = optional(paths, "extPlugin", "paths", absolute)
  const extBundledManifest = optional(paths, "extBundledManifest", "paths", absolute)
  if ((extPlugin === undefined) !== (extBundledManifest === undefined)) throw new CodePuppyBootstrapError("invalid", "paths.extBundledManifest")
  const userConfig = optional(paths, "userConfig", "paths", absolute)
  const registryChannel = optional(root, "registryChannel", "", channel)
  const platform = record(root.platform, "platform")
  only(platform, ["credentialRef", "modelProxyBaseURL", "defaultModelOverride", "directModelProxyBaseURL", "routeRef"], "platform")
  const modelProxyBaseURL = optional(platform, "modelProxyBaseURL", "platform", credentialFreeUrl)
  const directModelProxyBaseURL = optional(platform, "directModelProxyBaseURL", "platform", credentialFreeUrl)
  const routeRef = optional(platform, "routeRef", "platform", matching(FILE_REF)) as `{file:${string}}` | undefined
  const defaultModelOverride = optional(platform, "defaultModelOverride", "platform", nonEmptyText)
  const cloudMcp = optional(root, "cloudMcp", "", cloudMcpOf)
  const webSearch = record(root.webSearch, "webSearch")
  only(webSearch, ["killSwitch"], "webSearch")
  const policy = record(root.policy, "policy")
  only(policy, ["account"], "policy")
  const account = optional(policy, "account", "policy", matching(ACCOUNT))
  const network = record(root.network, "network")
  only(network, ["egressProxy"], "network")
  const egressProxy = optional(network, "egressProxy", "network", matching(EGRESS_PROXY))
  const engine = record(root.engine, "engine")
  only(engine, ["modelsFetch", "filewatcher"], "engine")
  if (engine.modelsFetch !== false) throw new CodePuppyBootstrapError("invalid", "engine.modelsFetch")
  const skills = record(root.skills, "skills")
  only(skills, ["factoryDirs"], "skills")
  if (!Array.isArray(skills.factoryDirs)) throw new CodePuppyBootstrapError("invalid", "skills.factoryDirs")
  const factoryDirs = skills.factoryDirs.map((dir, index) => absolute(dir, `skills.factoryDirs.${index}`))
  const permission = record(root.permission, "permission")
  only(permission, ["askTimeoutMs"], "permission")
  const askTimeoutMs = optional(permission, "askTimeoutMs", "permission", positiveSafeInteger)
  const switches = record(root.switches, "switches")
  only(switches, SWITCHES, "switches")
  const sidecarGeneration = optional(root, "sidecarGeneration", "", nonNegativeSafeInteger)
  const documents = optional(root, "documents", "", documentsOf)
  const launchers = optional(root, "launchers", "", launchersOf)
  const modelTimeouts = optional(root, "modelTimeouts", "", (value, at) => {
    const timeouts = record(value, at)
    only(timeouts, ["headersMs", "chunkMs"], at)
    return { headersMs: positiveSafeInteger(timeouts.headersMs, `${at}.headersMs`), chunkMs: positiveSafeInteger(timeouts.chunkMs, `${at}.chunkMs`) }
  })
  const memory = optional(root, "memory", "", (value, at) => {
    const settings = record(value, at)
    only(settings, ["injectDisabled"], at)
    if (settings.injectDisabled !== true) throw new CodePuppyBootstrapError("invalid", `${at}.injectDisabled`)
    return { injectDisabled: true as const }
  })
  const ownConnectors = optional(root, "ownConnectors", "", (value, at) => {
    const place = record(value, at)
    only(place, ["inUserConfig"], at)
    if (place.inUserConfig !== true) throw new CodePuppyBootstrapError("invalid", `${at}.inUserConfig`)
    return { inUserConfig: true as const }
  })
  return deepFreeze({
    v: CODEPUPPY_BOOTSTRAP_VERSION,
    purpose: matching(/^(interactive|automation)$/)(root.purpose, "purpose") as CodePuppyBootstrap["purpose"],
    paths: {
      userData: absolute(paths.userData, "paths.userData"),
      globalRoot: absolute(paths.globalRoot, "paths.globalRoot"),
      ...(paths.runtimeSnapshot === undefined ? {} : { runtimeSnapshot: absolute(paths.runtimeSnapshot, "paths.runtimeSnapshot") }),
      ...(userConfig === undefined ? {} : { userConfig }),
      initialDirectory: absolute(paths.initialDirectory, "paths.initialDirectory"),
      database: paths.database === ":memory:" ? ":memory:" : absolute(paths.database, "paths.database"),
      engineConfigDirectory: absolute(paths.engineConfigDirectory, "paths.engineConfigDirectory"),
      engineStorage,
      standaloneConfigDirectory: absolute(paths.standaloneConfigDirectory, "paths.standaloneConfigDirectory"),
      ...(extPlugin === undefined ? {} : { extPlugin }),
      ...(extBundledManifest === undefined ? {} : { extBundledManifest }),
      officeMcpManifest: absolute(paths.officeMcpManifest, "paths.officeMcpManifest"),
    },
    ...(registryChannel === undefined ? {} : { registryChannel }),
    engine: { modelsFetch: false, filewatcher: bool(engine.filewatcher, "engine.filewatcher") },
    platform: {
      credentialRef: matching(FILE_REF)(platform.credentialRef, "platform.credentialRef") as `{file:${string}}`,
      ...(modelProxyBaseURL === undefined ? {} : { modelProxyBaseURL }),
      ...(directModelProxyBaseURL === undefined ? {} : { directModelProxyBaseURL }),
      ...(routeRef === undefined ? {} : { routeRef }),
      ...(defaultModelOverride === undefined ? {} : { defaultModelOverride }),
    },
    ...(cloudMcp === undefined ? {} : { cloudMcp }),
    webSearch: { killSwitch: bool(webSearch.killSwitch, "webSearch.killSwitch") },
    skills: { factoryDirs },
    policy: account === undefined ? {} : { account },
    permission: askTimeoutMs === undefined ? {} : { askTimeoutMs },
    network: egressProxy === undefined ? {} : { egressProxy },
    switches: Object.fromEntries(SWITCHES.map((name) => [name, bool(switches[name], `switches.${name}`)])) as CodePuppyBootstrap["switches"],
    ...(sidecarGeneration === undefined ? {} : { sidecarGeneration }),
    ...(documents === undefined ? {} : { documents }),
    ...(launchers === undefined ? {} : { launchers }),
    ...(modelTimeouts === undefined ? {} : { modelTimeouts }),
    ...(memory === undefined ? {} : { memory }),
    ...(ownConnectors === undefined ? {} : { ownConnectors }),
  })
}

const SWITCHES = [
  "modelsDisabled",
  "identityDisabled",
  "behaviorDisabled",
  "promptRebrandDisabled",
  "automationDisabled",
  "readonlyDisabled",
  "ecosystemInherit",
  "extVerbose",
] as const satisfies readonly (keyof CodePuppyBootstrap["switches"])[]

/** sidecar 每个进程调用一次;第二次 ⇒ "republished"。把已校验的文档挂在 globalThis[Symbol.for("codepuppy.bootstrap")](与进程内 fetch 交接同一形状)。 */
export function publishCodePuppyBootstrap(document: CodePuppyBootstrap): void {
  if (slot[KEY] !== undefined) throw new CodePuppyBootstrapError("republished")
  slot[KEY] = deepFreeze(document)
}

let memo: { source: unknown; document: CodePuppyBootstrap } | undefined

/**
 * sidecar 与 ext 用。第一次读到某个已发布对象时,用**本 bundle 编进去的** parseCodePuppyBootstrap 解析并记住结果:
 * 未发布 ⇒ "unpublished";版本或形状与本 bundle 不符 ⇒ "version" / "invalid"。
 */
export function codepuppyBootstrap(): CodePuppyBootstrap {
  const document = tryCodePuppyBootstrap()
  if (!document) throw new CodePuppyBootstrapError("unpublished")
  return document
}

/** 引擎侧 Code Puppy 代码用:未发布 ⇒ undefined;已发布则同 codepuppyBootstrap()(本 bundle 解析,不符即抛)。 */
export function tryCodePuppyBootstrap(): CodePuppyBootstrap | undefined {
  const source = slot[KEY]
  if (source === undefined) return undefined
  if (memo?.source !== source) memo = { source, document: parseCodePuppyBootstrap(source) }
  return memo.document
}

/** 仅测试:撤掉已发布的文档(先例 `__resetCodePuppyEnvironmentForTests`)。 */
export function __resetCodePuppyBootstrapForTests(): void {
  delete slot[KEY]
  memo = undefined
}

function record(value: unknown, at: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new CodePuppyBootstrapError("invalid", at)
  const prototype = Object.getPrototypeOf(value)
  if (prototype !== Object.prototype && prototype !== null) throw new CodePuppyBootstrapError("invalid", at)
  return value as Record<string, unknown>
}

function only(value: Record<string, unknown>, keys: readonly string[], at: string) {
  const extra = Object.keys(value).find((key) => !keys.includes(key))
  if (extra !== undefined) throw new CodePuppyBootstrapError("invalid", join(at, extra))
}

function optional<T>(value: Record<string, unknown>, key: string, at: string, check: (field: unknown, at: string) => T): T | undefined {
  if (!(key in value)) return undefined
  return check(value[key], join(at, key))
}

function absolute(value: unknown, at: string): string {
  if (typeof value !== "string" || !path.isAbsolute(value)) throw new CodePuppyBootstrapError("invalid", at)
  return value
}

function cloudMcpOf(value: unknown, at: string): NonNullable<CodePuppyBootstrap["cloudMcp"]> {
  const cloud = record(value, at)
  only(cloud, ["name", "definition", "directUrl"], at)
  const directUrl = optional(cloud, "directUrl", at, credentialFreeUrl)
  const definition = record(cloud.definition, join(at, "definition"))
  only(definition, ["type", "url", "headers", "oauth", "codemode"], join(at, "definition"))
  if (definition.type !== "remote") throw new CodePuppyBootstrapError("invalid", join(at, "definition.type"))
  if (definition.oauth !== false) throw new CodePuppyBootstrapError("invalid", join(at, "definition.oauth"))
  if (definition.codemode !== false) throw new CodePuppyBootstrapError("invalid", join(at, "definition.codemode"))
  const headers = record(definition.headers, join(at, "definition.headers"))
  only(headers, ["Authorization"], join(at, "definition.headers"))
  const name = text(cloud.name, join(at, "name"))
  if (name === "") throw new CodePuppyBootstrapError("invalid", join(at, "name"))
  return {
    name,
    ...(directUrl === undefined ? {} : { directUrl }),
    definition: {
      type: "remote",
      url: credentialFreeUrl(definition.url, join(at, "definition.url")),
      headers: { Authorization: matching(BEARER_FILE_REF)(headers.Authorization, join(at, "definition.headers.Authorization")) as `Bearer {file:${string}}` },
      oauth: false,
      codemode: false,
    },
  }
}

const DOCUMENT_PATHS = ["python", "assets", "templates", "documentRuntimeRoot", "verify", "render", "recalculate"] as const
const PIN_KEYS = ["id", "family", "target", "version", "originUrl", "sha256", "bytes", "provenanceUrl"] as const

function documentsOf(value: unknown, at: string): DocumentBootstrap {
  const documents = record(value, at)
  only(documents, [...DOCUMENT_PATHS, "libreoffice"], at)
  if (!Array.isArray(documents.libreoffice)) throw new CodePuppyBootstrapError("invalid", join(at, "libreoffice"))
  const libreoffice = documents.libreoffice.map((entry, index) => {
    const pin = record(entry, join(at, `libreoffice.${index}`))
    const field = (key: string) => join(at, `libreoffice.${index}.${key}`)
    only(pin, PIN_KEYS, join(at, `libreoffice.${index}`))
    if (pin.family !== "libreoffice") throw new CodePuppyBootstrapError("invalid", field("family"))
    const target = matching(/^(?:darwin-arm64|win32-x64)$/)(pin.target, field("target")) as "darwin-arm64" | "win32-x64"
    return {
      id: matching(new RegExp(`^libreoffice/${target}/[^/]+$`))(pin.id, field("id")) as PinnedFiles["files"][number]["id"],
      family: "libreoffice" as const,
      target,
      version: nonEmptyText(pin.version, field("version")),
      originUrl: matching(/^https:\/\//)(pin.originUrl, field("originUrl")),
      sha256: matching(/^[0-9a-f]{64}$/)(pin.sha256, field("sha256")),
      bytes: positiveSafeInteger(pin.bytes, field("bytes")),
      provenanceUrl: matching(/^https:\/\//)(pin.provenanceUrl, field("provenanceUrl")),
    }
  })
  return {
    ...(Object.fromEntries(DOCUMENT_PATHS.map((key) => [key, absolute(documents[key], join(at, key))])) as Omit<DocumentBootstrap, "libreoffice">),
    libreoffice,
  }
}

const LAUNCHER_PATHS = ["uv", "uvx", "node", "npmCli", "npxCli", "runtimeRoot"] as const

function launchersOf(value: unknown, at: string): LauncherEnvironment {
  const launchers = record(value, at)
  only(launchers, ["platform", "pinSet", ...LAUNCHER_PATHS, "pythonFileId", "packageManagerEnv", "environment", "firstPartyCacheRoots"], at)
  const platform = matching(/^(?:darwin-arm64|win32-x64)$/)(launchers.platform, join(at, "platform")) as LauncherEnvironment["platform"]
  const table = (key: string, check: (field: unknown, at: string) => string, name = (_: string) => true) => {
    const entries = Object.entries(record(launchers[key], join(at, key)))
    for (const [field] of entries) if (!name(field)) throw new CodePuppyBootstrapError("invalid", join(at, `${key}.${field}`))
    return Object.fromEntries(entries.map(([field, item]) => [field, check(item, join(at, `${key}.${field}`))]))
  }
  return {
    platform,
    pinSet: matching(/^[0-9a-f]{64}$/)(launchers.pinSet, join(at, "pinSet")),
    ...(Object.fromEntries(LAUNCHER_PATHS.map((key) => [key, absolute(launchers[key], join(at, key))])) as Pick<LauncherEnvironment, (typeof LAUNCHER_PATHS)[number]>),
    pythonFileId: matching(new RegExp(`^python/${platform}/[^/]+$`))(launchers.pythonFileId, join(at, "pythonFileId")) as LauncherEnvironment["pythonFileId"],
    // #1759 R1 locations are absolute paths; launcher defaults are plain values; cache roots are keyed by one protected entry ID.
    packageManagerEnv: table("packageManagerEnv", absolute),
    environment: table("environment", text),
    firstPartyCacheRoots: table("firstPartyCacheRoots", absolute, (field) => field !== "" && field !== "." && field !== ".." && !/[\\/\x00-\x1f:]/.test(field)),
  }
}

/** Request-boundary read only: an unavailable route leaves the original destination intact. */
export function routePlatformUrl(url: string, preferredBase?: string, directBase?: string, routeRef?: string): string {
  if (!preferredBase || !directBase || !routeRef || !FILE_REF.test(routeRef)) return url
  try {
    if (readFileSync(routeRef.slice(6, -1), "utf8") !== "direct") return url
    const preferred = new URL(preferredBase)
    const request = new URL(url)
    preferred.hostname = preferred.hostname.replace(/\.$/, "")
    request.hostname = request.hostname.replace(/\.$/, "")
    const prefix = preferred.pathname.replace(/\/+$/, "")
    if (request.origin !== preferred.origin || (request.pathname !== prefix && !request.pathname.startsWith(`${prefix}/`))) return url
    const direct = new URL(directBase)
    direct.pathname = direct.pathname.replace(/\/+$/, "") + request.pathname.slice(prefix.length)
    direct.search = request.search
    direct.hash = request.hash
    return direct.toString()
  } catch {
    return url
  }
}

function credentialFreeUrl(value: unknown, at: string): CredentialFreeUrl {
  if (typeof value !== "string" || !isCredentialFreeUrl(value)) throw new CodePuppyBootstrapError("invalid", at)
  return value
}

function matching(pattern: RegExp) {
  return (value: unknown, at: string): string => {
    if (typeof value !== "string" || !pattern.test(value)) throw new CodePuppyBootstrapError("invalid", at)
    return value
  }
}

function nonEmptyText(value: unknown, at: string): string {
  if (text(value, at) === "") throw new CodePuppyBootstrapError("invalid", at)
  return value as string
}

function text(value: unknown, at: string): string {
  if (typeof value !== "string") throw new CodePuppyBootstrapError("invalid", at)
  return value
}

function positiveSafeInteger(value: unknown, at: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value <= 0) throw new CodePuppyBootstrapError("invalid", at)
  return value
}

function nonNegativeSafeInteger(value: unknown, at: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new CodePuppyBootstrapError("invalid", at)
  return value
}

function bool(value: unknown, at: string): boolean {
  if (typeof value !== "boolean") throw new CodePuppyBootstrapError("invalid", at)
  return value
}

function channel(value: unknown, at: string): "stable" | "preview" | "dev" {
  if (value === "stable" || value === "preview" || value === "dev") return value
  throw new CodePuppyBootstrapError("invalid", at)
}

function join(at: string, key: string) {
  return at === "" ? key : `${at}.${key}`
}

function deepFreeze<T>(value: T): T {
  if (typeof value !== "object" || value === null || Object.isFrozen(value)) return value
  for (const child of Object.values(value)) deepFreeze(child)
  return Object.freeze(value)
}
