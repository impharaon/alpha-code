import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { parse as parseJsonc } from "jsonc-parser"
import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { readCredentialTable, credentialLayout } from "../../../ext/host/main/codepuppy-secret-files"
// #607:alpha 注入的**执行级**闸门。#603 R2 勘破的缺口:全仓没有任何测试 import 过 sidecar.ts
// (它的第一个 import 就是 bun 未实现的 `node:module` registerHooks,顶层还有 getParentPort()),
// 于是「注入到底有没有跑起来」零覆盖 —— 而 injectCodePuppyConfig 有一层**函数级 catch**,内部任何
// 抛错都被静默吞掉,可见症状只是「模型全灰 / 正在同步」(2026-07-24 事故的表现)。
//
// 本文件执行的是**生产 composition**:真 injectCodePuppyConfig + 真 12 个 sibling 模块 + 真临时盘,
// 不重写生产接线；异常反向臂只注入一次 existsSync 故障(rev2c ③″3-1 禁止镜像)。
// 唯一的替身是反向闸门里拦截 `console.warn` 这个**日志 sink** —— 它证明生产代码调用了 warn,
// 不证明真实 stderr 输出。不写「零替身」:那句话与下方的拦截冲突,而交付物不得声称未达成的状态
// (rev2c ③″3-6/12)。
//   · 正向闸门:content 必须携带 model / policies(provider.use)/ providers / 四个 alpha agent / {file:} ref。
//   · `#1667`(#1662 L5,清点表 C2 / C4 / C9,接口文档 I9):注入直接写 OpenCode 2 的配置键,不经环境变量交给引擎
//     (结果里带着 `config.content` / `config.file` / `models.file`,sidecar 放进 `start()` 的选项);判据用上游自己的
//     normalize 与 `Config.Info` / `Permission.Ruleset` 解码,零诊断、零改写;v2 读侧的那座 `OPENCODE_CONFIG_DIR` 桥已删除。
//   · 反向闸门(rev2c ③″3-7):用只读文件存在性边界的异常触发那层 catch,并要求 ①失败必须出声 ②正向闸门的断言体在这条路径上**真的转红**。
//
// 边界,不谎报:catch 语义本票不改(#607 明令等价搬迁),**生产端仍然会吞掉抛错**。本文件改变的
// 是「吞掉之后无人知晓」——从此任何让注入抛错的回归都会撞红正向闸门。
//
// #613 追加:生产侧不再沉默 —— injectCodePuppyConfig 把结果作为返回值交出(sidecar.ts 随 ready IPC
// 上报 main,终态生产者发布 "injection-failed")。本文件锁链条的第一环:返回值,含 R1 Blocker 1
// 的 v2 桥反向闸门(v1 成功 + v2 桥失败曾被自吞 catch 报成 ok:true,而 picker 只经 v2 目录读模型)。
// 第二环(sidecar.ts 转发)在 R1 后一分为二:「失败值真的上车」由可真执行的 buildReadyMessage
// 运行时闸门守(sidecar-ready-message.test.ts —— 纯文本锚被 `injection.error && undefined`
// 变异实证绕过);留在本文件的源码锚只锁 bun 无法运行时验证的接线事实(唯一通路 + 捕获值整体入参)。

import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test"
import { Schema } from "effect"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { Config as ConfigSchema } from "@opencode/schema/config"
import { Permission } from "@opencode/schema/permission"
import { ConfigNormalize } from "@opencode/core/config/normalize"
import { CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID } from "../../../ext/host/shared/codepuppy-config"
import { catalogRules } from "../../../ext/src/policy/catalog"
import { evaluate } from "../../../ext/src/policy/gate"
import { COMPUTER_USE_MCP_NAME } from "../../../ext/host/shared/computer-use-service"
import {
  ECOSYSTEM_COMPATIBILITY_PLUGIN,
  ENGINE_EXPERIMENTAL_FLAGS,
  HELD_UPSTREAM_PLUGINS,
  UPSTREAM_ONLY_PLUGINS,
  injectCodePuppyConfig,
} from "../../../ext/host/main/codepuppy-config-injection"
import { ProviderPlugins } from "@opencode/core/plugin/provider"
import { GatewayDiscoveryPlugin } from "@opencode/core/plugin/provider/discovery"
import { ConfigFlag } from "@opencode/schema/config/flag"
import { ModelsDevPlugin } from "@opencode/core/plugin/models-dev"
import { WellKnownPlugin } from "@opencode/core/wellknown/plugin"
import BrowserPlugin from "../../../plugin-browser/src/index"
import { SkillPlugin } from "@opencode/core/plugin/skill"
import { Permission } from "@opencode/core/permission"
import { engineModelsPath, explicitConfigPath, writeEngineConfigForFork } from "./engine-explicit-config"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { readRuntimeSnapshot, runtimeSnapshotPath, skillProjectionLeaf } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { pluginText } from "@codepuppy/kernel"
import { customProviderSecretName, secretFilePath } from "../../../ext/host/main/codepuppy-secret-files"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { installCustomMcp } from "./packages-store/custom"
import { NEUTRALIZED_MCP_SERVER } from "../../../ext/host/main/mcp-default-deny"
import { CLOUD_WEB_SEARCH_TOOL_ID } from "../../../ext/host/main/cloud-web-search"
import { PLATFORM_API_KEY_PLACEHOLDER } from "../../../ext/host/main/codepuppy-models"
import {
  CODEPUPPY_INIT_DESCRIPTION,
  CODEPUPPY_INIT_TEMPLATE,
  CODEPUPPY_REVIEW_DESCRIPTION,
  CODEPUPPY_REVIEW_TEMPLATE,
} from "../../../ext/src/codepuppy-prompts"
import { providerAllowList, publishProviderAllowList } from "../../../ext/src/provider-allow"
import { publishTestBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import type { CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { handOverCredentials, mainCredentialTable } from "../../test-component/credential-table"
import { publishCodePuppyCredentials } from "@opencode/util/codepuppy-credentials"
/** `#1897`:原生云工具在引擎里的 id 就是名单里的名字(插件工具不带命名空间)。 */
const CLOUD_DISPATCH_TOOL_ID = "cloud_dispatch"

// 注入读到的每一个 env 输入 + 它自己写出的 env 输出:逐个快照/清空/还原,
// 既隔离宿主机真实配置,也不把注入结果泄漏给同进程的其它测试文件。
const MANAGED = [
  "CODEPUPPY_JSONC_TRUTH_DISABLE",
  "CODEPUPPY_LEGACY_INSTALL_ROOT",
  "CODEPUPPY_GLOBAL_DIR",
  "CODEPUPPY_OPENCODE_HOME",
  "CODEPUPPY_ECOSYSTEM_INHERIT",
  "XDG_CONFIG_HOME",
  "OPENCODE_CONFIG",
  "OPENCODE_CONFIG_CONTENT",
  "OPENCODE_CONFIG_DIR",
  "OPENCODE_MODELS_PATH",
  "CODEPUPPY_IDENTITY_DISABLE",
  "CODEPUPPY_BEHAVIOR_DISABLE",
  "CODEPUPPY_MODELS_DISABLE",
  "CODEPUPPY_AUTOMATION_DISABLE",
  "CODEPUPPY_READONLY_DISABLE",
  "XDG_DATA_HOME",
  "CODEPUPPY_FACTORY_SKILL_DIRS",
  "CODEPUPPY_PROMPT_REBRAND_DISABLE",
] as const

const PLATFORM_KEY = "sk-platform-injection-gate"
const BYOK_KEY = "sk-deepseek-injection-gate"
const DEFAULT_MODEL = "deepseek/deepseek-chat"
const EXT_DIR = "/Applications/Code Puppy.app/Contents/Resources/codepuppy-ext"

const saved: Record<string, string | undefined> = {}
let tmp = ""
let userData = ""
let ledger: ReturnType<typeof packageStoreFixture> | undefined

// `#1698` G2:平台地址、默认模型覆盖与 kill-switch 由 main 写进启动文档(sidecar 在注入之前发布),不再经环境。
// 用例改这份状态,inject() 每次按它重新发布一份,再调注入 —— 与生产「每次 fork 一份文档」同序。
type DocState = {
  baseURL?: string
  defaultModel?: string
  killSwitch?: boolean
  // G3:运维开关与出厂技能目录(main 从 CODEPUPPY_* 运维变量与 boot 时的出厂技能对账写进文档)
  switches?: Partial<CodePuppyBootstrap["switches"]>
  factoryDirs?: string[]
  ownConnectors?: CodePuppyBootstrap["ownConnectors"]
}
let doc: DocState = {}
const publishDoc = () =>
  publishTestBootstrap({
    globalRoot: process.env.CODEPUPPY_GLOBAL_DIR!,
    userData,
    // 生产里是 engineGlobalConfigDirectory(XDG_CONFIG_HOME/opencode);这里同样指向测试的空 XDG 目录
    engineConfigDirectory: path.join(process.env.XDG_CONFIG_HOME!, "opencode"),
    platform: {
      ...(doc.baseURL ? { modelProxyBaseURL: doc.baseURL } : {}),
      ...(doc.defaultModel !== undefined ? { defaultModelOverride: doc.defaultModel } : {}),
    },
    killSwitch: doc.killSwitch ?? false,
    ...(doc.switches ? { switches: doc.switches } : {}),
    ...(doc.factoryDirs ? { factoryDirs: doc.factoryDirs } : {}),
    ...(doc.ownConnectors ? { ownConnectors: doc.ownConnectors } : {}),
  })
const setSwitch = (name: keyof CodePuppyBootstrap["switches"]) => (doc.switches = { ...doc.switches, [name]: true })

/** 按 main 的 syncSecretFiles 姿势把密钥种进 {file:} 通道(A6:env 里从不出现密钥值)。 */
const plantSecret = (varName: string, value: string) => {
  const file = secretFilePath(userData, varName)
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, value, { mode: 0o600 })
}

beforeEach(() => {
  for (const k of MANAGED) {
    saved[k] = process.env[k]
    delete process.env[k]
  }
  tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-inject-")))
  process.env.CODEPUPPY_GLOBAL_DIR = path.join(tmp, "codepuppy-state", "env", "dev")
  fs.mkdirSync(process.env.CODEPUPPY_GLOBAL_DIR, { recursive: true })
  // 用户全局引擎配置面(injectMcpDefaultDeny 的枚举源)—— 指向空目录,宿主机 ~/.config/opencode 不得渗进断言。
  process.env.XDG_CONFIG_HOME = path.join(tmp, "xdg")
  process.env.CODEPUPPY_OPENCODE_HOME = path.join(tmp, "opencode-home")
  process.env.XDG_DATA_HOME = path.join(tmp, "xdg-data")
  for (const d of [process.env.XDG_CONFIG_HOME, process.env.CODEPUPPY_OPENCODE_HOME, process.env.XDG_DATA_HOME])
    fs.mkdirSync(d, { recursive: true })
  userData = path.join(tmp, "userdata")
  fs.mkdirSync(userData, { recursive: true })
  doc = {}
})

afterEach(async () => {
  await ledger?.close(); ledger = undefined
  unpublishTestBootstrap()
  publishProviderAllowList(undefined)
  for (const k of MANAGED) {
    if (saved[k] === undefined) delete process.env[k]
    else process.env[k] = saved[k]
  }
  try {
    fs.rmSync(tmp, { recursive: true, force: true })
  } catch {
    /* best effort */
  }
})

/** I-46:注入里每个不装的上游插件都是一条移除指令。 */
const UPSTREAM_REMOVALS = UPSTREAM_ONLY_PLUGINS.map((id) => `-${id}`)

const givenLoggedInWithByok = () => {
  plantSecret("CODEPUPPY_API_KEY", PLATFORM_KEY)
  plantSecret("DEEPSEEK_API_KEY", BYOK_KEY)
  doc.baseURL = "https://gateway.example.invalid/v1"
  doc.defaultModel = DEFAULT_MODEL
}

type Rule = { action: string; resource: string; effect: string }
type Injected = {
  plugins?: string[]
  experimental?: Record<string, boolean>
  model?: unknown
  policies?: Rule[]
  providers?: Record<string, { settings?: { apiKey?: unknown; baseURL?: unknown }; package?: string; models?: Record<string, any> }>
  agents?: Record<string, { permissions?: Rule[]; system?: string; disabled?: boolean }>
  permissions?: Rule[]
  mcp?: { servers?: Record<string, unknown> }
  skills?: string[]
  commands?: Record<string, { template: string; description?: string; subagent?: boolean; subtask?: boolean }>
  command?: unknown
}

/** 与生产同序(SPEC-engine-config-fence BR-03):main 在 fork 前按同一份启动文档写显式文件、模型底表与种子,sidecar 再注入。 */
function inject(extPluginPath?: string) {
  publishDoc()
  const main = writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument)
  handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1)
  const result = injectCodePuppyConfig(userData, extPluginPath, "stable", codepuppyBootstrap().paths.userConfig ?? null)
  // `#1667`(编排器裁决 r1 第 2 条、C7 重裁):`config.file` 是 main 合成的显式文件;出厂命令、skills 与第一层 policies 在那里。
  const explicit = JSON.parse(fs.readFileSync(main.watch.file, "utf8")) as Injected & { $schema?: string; command?: unknown }
  const user = result.config.file && fs.existsSync(result.config.file) ? parseJsonc(fs.readFileSync(result.config.file,"utf8")) as Injected : undefined
  return { result, config: JSON.parse(result.config.content) as Injected, explicit, user, main }
}

const allows = (rules: Rule[] | undefined, action: string, resource = "*") =>
  rules?.filter((rule) => rule.action === action && rule.resource === resource).at(-1)?.effect

/**
 * 正向闸门的断言体。**反向用例会把同一个函数对着「注入抛错之后」的产物再跑一遍并要求它抛** ——
 * 所以这里每一条 expect 既是正向锁也是反向锁,不得改成宽松断言(改宽 = 两个闸门同时失效)。
 */
function assertInjectedFacts(content: string, userDataPath: string): void {
  const config = JSON.parse(content) as Injected
  expect(config.model).toBe(DEFAULT_MODEL)
  // provider.use:先拒全部、再逐个放行 —— 2.x 的 provider 白名单(v1 的 enabled_providers)。
  expect(config.policies?.[0]).toEqual({ action: "provider.use", resource: "*", effect: "deny" })
  for (const id of ["codepuppy", "deepseek-byok", CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID])
    expect(config.policies).toContainEqual({ action: "provider.use", resource: id, effect: "allow" })
  // 白名单里的每个 id 必须真有节点定义,否则白名单是空头支票。
  expect(Object.keys(config.providers ?? {})).toEqual(expect.arrayContaining(["codepuppy", "deepseek-byok"]))
  expect(Object.keys(config.agents ?? {})).toEqual(
    expect.arrayContaining(["codepuppy-readonly", "codepuppy-ask", "codepuppy-unsandboxed"]),
  )
  for (const agent of ["codepuppy-ask"])
    expect(allows(config.agents?.[agent]?.permissions, "tool-policy-default")).toBe("ask")
  // A6:BYOK 密钥以 {file:} ref 进 content,明文永不进;平台 provider 只带非凭据占位值(REQ-236 `#1562`)。
  expect(config.providers!.codepuppy.settings!.apiKey).toBe(PLATFORM_API_KEY_PLACEHOLDER)
  expect(config.providers!["deepseek-byok"].settings!.apiKey).toBe(`{file:${secretFilePath(userDataPath, "DEEPSEEK_API_KEY")}}`)
  expect(content).not.toContain(PLATFORM_KEY)
  expect(content).not.toContain(BYOK_KEY)
}

/**
 * C2 判据:上游 normalize 对这份产物零诊断、除 `model` 的短写被规范成 `{ providerID, model }` 之外零改写(短写是 2.x 自己的
 * 合法写法,`ConfigModel.Selection`),并且过 `Config.Info` 解码。写回 v1 的任何一个旧键(`provider` / `agent` / `permission` /
 * `plugin` / `enabled_providers` / lone `enabled:false` 的 MCP 叶子…)都会在这里变成诊断或改写。
 */
function assertNativeV2(content: string) {
  const input = JSON.parse(content)
  const normalized = ConfigNormalize.normalize(input)
  expect(normalized.type).toBe("normalized")
  expect(normalized.diagnostics).toEqual([])
  const decoded = Schema.decodeUnknownSync(ConfigSchema.Info)(input)
  if (normalized.type === "normalized")
    expect(normalized.encoded).toEqual(input.model === undefined ? input : { ...input, model: { ...decoded.model } })
}

describe("injectCodePuppyConfig —— 注入组合体的执行级闸门(#607)", () => {
  test("正向闸门:生产 composition 跑通,结果携带 model/policies/providers/四个 alpha agent/{file:} ref", () => {
    givenLoggedInWithByok()

    const { result, main, user } = inject(EXT_DIR)

    expect(result.ok).toBe(true)
    assertInjectedFacts(result.config.content, userData)
    // `config.file` 是 main 合成的显式文件(Code Puppy 自己的 userData 下),当前环境的 codepuppy.jsonc 在里面;治理过的模型目录快照经 `models.file`。
    expect(result.config.file).toBe(explicitConfigPath(userData))
    expect(main.watch.userConfig).toBe(path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc"))
    expect(result.models.file).toBe(engineModelsPath(userData))
    // #857:早到的 models.dev 底表从**同一份**投影机械派生:每个 provider 的模型集合与注入的 providers 相同,带就绪标记,不带 key。
    const raw = fs.readFileSync(result.models.file!, "utf8")
    const base = JSON.parse(raw) as Record<string, { models: Record<string, unknown> }>
    expect(Object.keys(base).sort()).toEqual(["codepuppy", "deepseek-byok", CODEPUPPY_V2_CATALOG_READY_PROVIDER_ID].sort())
    for (const id of ["codepuppy", "deepseek-byok"]) {
      expect(Object.keys(base[id]!.models).sort()).toEqual(Object.keys(user!.providers![id]!.models!).sort())
      expect(JSON.parse(result.config.content).providers[id].models).toEqual(user!.providers![id]!.models)
    }
    expect(raw).not.toContain(PLATFORM_KEY)
    expect(raw).not.toContain(BYOK_KEY)
    expect(raw).not.toContain("apiKey")
  })

  test("`#1698` 注入没有无文档模式:没发布启动文档 ⇒ 直接抛(sidecar 的 start() 报错退出),不按「未登录、开关全关」猜", () => {
    unpublishTestBootstrap()
    handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1)
    expect(() => injectCodePuppyConfig(userData, EXT_DIR, "stable", null)).toThrow(expect.objectContaining({ reason: "unpublished" }))
  })

  test("C4:不再经环境变量交给引擎,也不再写 v2 读侧的桥目录", () => {
    givenLoggedInWithByok()
    inject(EXT_DIR)
    for (const name of ["OPENCODE_CONFIG", "OPENCODE_CONFIG_CONTENT", "OPENCODE_CONFIG_DIR", "OPENCODE_MODELS_PATH"])
      expect([name, process.env[name]]).toEqual([name, undefined])
    expect(fs.existsSync(path.join(userData, "codepuppy-engine-config", "opencode.jsonc"))).toBe(false)
    expect(fs.existsSync(path.join(userData, "codepuppy-engine-config", "opencode.json"))).toBe(false)
  })

  test("继承来的 OPENCODE_CONFIG_CONTENT 不是起点(每次 fork 从零起;引擎本来也不读这个变量)", () => {
    givenLoggedInWithByok()
    process.env.OPENCODE_CONFIG_CONTENT = JSON.stringify({ mcp: { codepuppy: { type: "remote", url: "https://inherited.example/mcp" } } })
    const { result } = inject(EXT_DIR)
    expect(result.config.content).not.toContain("inherited.example")
  })

  test("C2:内联文档与显式文件都直接是 OpenCode 2 的配置键 —— 上游 normalize 零诊断、零改写,过 Config.Info 解码(登录 + BYOK 态,带出厂技能与命令)", () => {
    givenLoggedInWithByok()
    doc.factoryDirs = [path.join(tmp, "factory")]
    const { result, config, explicit } = inject(EXT_DIR)
    // 出厂命令与 skills 只在显式文件里(编排器裁决 r1 第 2 条),内联文档不再带
    expect(config.skills).toBeUndefined()
    expect(config.commands).toBeUndefined()
    expect(explicit?.skills).toEqual([path.join(tmp, "factory"), "./.codepuppy/skills"])
    expect(Object.keys(explicit?.commands ?? {})).toEqual(["init", "review"])
    assertNativeV2(result.config.content)
    assertNativeV2(fs.readFileSync(result.config.file!, "utf8"))
  })

  test("C7(重裁):provider 白名单的 policies 写进显式文件(第一层),与内联文档里那份(第二层)逐条相同、出自同一次计算", () => {
    givenLoggedInWithByok()
    const { config, explicit } = inject(EXT_DIR)
    const byAction = (rules: Rule[] | undefined, action: string) => (rules ?? []).filter((rule) => rule.action === action)
    expect(byAction(explicit?.policies, "provider.use")).toEqual(byAction(config.policies, "provider.use"))
    expect(byAction(config.policies, "provider.use").length).toBeGreaterThan(1)
    expect(explicit?.policies?.[0]).toEqual({ action: "provider.use", resource: "*", effect: "deny" })
  })

  test("`#1662` / `#1698` 供应商白名单交给 ext:进程内发布的集合逐条等于策略里放行的那些(同一次计算),不进环境;注入关着 ⇒ 撤掉", () => {
    givenLoggedInWithByok()
    const { config } = inject(EXT_DIR)
    const allowed = (config.policies ?? []).filter((policy) => policy.action === "provider.use" && policy.effect === "allow").map((policy) => policy.resource)
    expect(allowed.length).toBeGreaterThan(1)
    expect([...(providerAllowList() ?? [])]).toEqual(allowed)
    // R30:不进环境(引擎派生的子进程拿不到)
    expect(process.env.CODEPUPPY_PROVIDER_ALLOW).toBeUndefined()
    setSwitch("modelsDisabled")
    inject(EXT_DIR)
    expect(providerAllowList()).toBeUndefined()
  })

  test("user and factory stay separate; invalid edits retain last-good and the user command keeps its own layer", () => {
    const truth = path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc")
    fs.writeFileSync(truth, `{ "commands": { "init": { "template": "my own init" } }, "mcp": { "servers": { "tool": { "transport": "stdio", "command": "t" } } } }`)
    const { user, explicit } = inject(EXT_DIR)
    expect(user?.commands).toEqual({ init: { template: "my own init" } })
    expect(Object.keys(explicit?.commands ?? {})).toEqual(["init", "review"])
    expect(user?.mcp).toEqual({ servers: { tool: { transport: "stdio", command: "t" } } } as never)
    fs.writeFileSync(truth, "{ broken")
    const next = inject(EXT_DIR)
    expect(next.user).toEqual(user)
    expect(next.explicit).toEqual(explicit)
  })

  test("I9:每一份注入的 permissions(顶层与各 agent)都能用 Permission.Ruleset 解码;动作名用 2.x 的,不出现 bash / task / apply_patch", () => {
    givenLoggedInWithByok()
    doc.killSwitch = true
    const { config } = inject(EXT_DIR)
    const rulesets = [config.permissions ?? [], ...Object.values(config.agents ?? {}).map((agent) => agent.permissions ?? [])]
    expect(rulesets.length).toBe(4)
    for (const ruleset of rulesets) expect(() => Schema.decodeUnknownSync(Permission.Ruleset)(ruleset)).not.toThrow()
    const actions = rulesets.flat().map((rule) => rule.action)
    for (const legacy of ["bash", "task", "apply_patch"]) expect(actions).not.toContain(legacy)
    expect(actions).toEqual(expect.arrayContaining(["shell", "subagent", "tool-policy-default"]))
    // 档位载体的伪动作原样保留(接口文档 I9):L4 的执行闸读 `{ action: "tool-policy-default", resource: "*" }`。
    expect(config.agents?.["codepuppy-ask"]?.permissions).toContainEqual({ action: "tool-policy-default", resource: "*", effect: "ask" })
  })

  test("S6 / C9:plugins 写 ext 目录与移除指令 -opencode.config.compatibility;CODEPUPPY_ECOSYSTEM_INHERIT=1 时不写这一条(I-46 的移除指令照写)", () => {
    expect(inject(EXT_DIR).config.plugins).toEqual([EXT_DIR, `-${ECOSYSTEM_COMPATIBILITY_PLUGIN}`, ...UPSTREAM_REMOVALS])
    setSwitch("ecosystemInherit")
    expect(inject(EXT_DIR).config.plugins).toEqual([EXT_DIR, ...UPSTREAM_REMOVALS])
  })

  test("I-46:不装的上游插件 = 上游 ProviderPlugins 除 guarded 的 opencode.provider.opencode 外的全部 36 个 + models.dev / wellknown / browser / skill / 网关发现 + 未决定的新增,逐条与上游自己的 id 相同", () => {
    // #1994 §4.1.1:opencode.skill(上游 `skill://opencode`、`skill://report`)同样不装。
    const providers = ProviderPlugins.map((plugin) => plugin.id).filter((id) => id !== "opencode.provider.opencode")
    expect(providers).toHaveLength(36)
    expect([...UPSTREAM_ONLY_PLUGINS]).toEqual([...providers, ModelsDevPlugin.id, WellKnownPlugin.Plugin.id, BrowserPlugin.id, SkillPlugin.Plugin.id, GatewayDiscoveryPlugin.id, ...HELD_UPSTREAM_PLUGINS])
  })

  test("定时任务复用 build,不注入额外自动化助手", () => {
    const agents = inject(EXT_DIR).config.agents ?? {}
    expect(Object.keys(agents)).toEqual(expect.arrayContaining(["codepuppy-readonly", "codepuppy-ask", "codepuppy-unsandboxed"]))
    expect(agents["codepuppy-automation"]).toBeUndefined()
    expect(agents["codepuppy-automation-standard"]).toBeUndefined()
  })

  test("OOR-1 / U1:引擎的每个实验开关都显式写值 —— todo 开,其余全关;引擎自带的定时任务关(ADR-022)", () => {
    const config = inject(EXT_DIR).config
    expect(config.experimental).toEqual(Object.fromEntries(Object.keys(ConfigFlag.registry).map((key) => [key, key === "todo"])))
    expect(config.experimental).toEqual({ ...ENGINE_EXPERIMENTAL_FLAGS })
    expect(config.automations).toBe(false)
  })

  /** Main's snapshot publishes enabled skill discovery directories, with no legacy pointers; each is a validated package skill's projection (#1994 §4.2.2). */
  const plantGeneration = (key: string, enabled: string[]) => {
    const root = process.env.CODEPUPPY_GLOBAL_DIR!
    const projection = (name: string) => path.join(root, "snapshot-skills", skillProjectionLeaf({ scope: "global", packageId: "created:planted" }, "skill:" + name))
    const dir = projection(key)
    fs.mkdirSync(dir, { recursive: true })
    const file = layoutPaths(userData).runtimeSnapshot
    fs.mkdirSync(path.dirname(file), { recursive: true })
    const revision = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")).revision + 1 : 1
    const invocation = { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal", paths: [], preloadSkills: [] }
    const entries = enabled.map(name => ({ entry: { id: "skill:" + name, kind: "skill", sourceName: name, sourcePath: "skills/" + name + "/SKILL.md", directory: "skills/" + name, instruction: pluginText(`Skill ${name}.`, "instruction"), invocation, display: {}, dependencies: [], mcpDependencies: [] }, hostName: name, enabled: true, tripped: false }))
    const packages = enabled.length ? [{ packageId: "created:planted", provider: "created", name: "planted", scope: "global", manifestDigest: `sha256:${"a".repeat(64)}`, packageRoot: path.join(root, "planted"), pluginData: path.join(root, "planted-data"), hostCode: false, entries, secrets: [], options: {}, secretRefs: {}, grants: [] }] : []
    fs.writeFileSync(file, JSON.stringify({ v: 1, revision, packages, projectTrust: [], enabledSkillDirs: enabled.map(name => ({ scope: "global", dir: projection(name) })) }))
    return dir
  }

  test("接缝裁决 A / 裁决 r3 第 1 条:显式文件的 skills = 出厂技能目录 + 已启用技能当前那一代的真实目录 + 项目技能目录(编排器裁决 2026-11-12);没启用的不写", () => {
    // 项目技能目录那一条相对路径恒在(2.x 按会话所在的项目目录解析它),没有任何其它输入时就只有它
    expect(inject(EXT_DIR).explicit?.skills).toEqual(["./.codepuppy/skills"])
    const factory = [path.join(tmp, "factory", "a"), path.join(tmp, "factory", "b")]
    doc.factoryDirs = factory
    const live = plantGeneration("skill--enabled-one", ["skill--enabled-one"])
    plantGeneration("skill--not-enabled", ["skill--enabled-one"])
    expect(inject(EXT_DIR).explicit?.skills).toEqual([...factory, live, "./.codepuppy/skills"])
    // 不再有任何软链(owner 2026-07-07「不用 symlink」)
    expect(fs.existsSync(path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "skills-live"))).toBe(false)
    // 账本缺失 ⇒ 生成目录一个都不写(ext 的 fail-closed 门原样生效),出厂目录照旧
    fs.rmSync(layoutPaths(userData).runtimeSnapshot)
    expect(inject(EXT_DIR).explicit?.skills).toEqual([...factory, "./.codepuppy/skills"])
  })

  test("接缝裁决 C / 裁决 r1 第 2 条:显式文件的 commands 写出厂 /init、/review —— 文字逐字来自 ext 登记的模板,review 用 2.x 原生键 subagent: true;CODEPUPPY_PROMPT_REBRAND_DISABLE=1 ⇒ 不写", () => {
    expect(inject(EXT_DIR).explicit?.commands).toEqual({
      init: { template: CODEPUPPY_INIT_TEMPLATE, description: CODEPUPPY_INIT_DESCRIPTION },
      review: { template: CODEPUPPY_REVIEW_TEMPLATE, description: CODEPUPPY_REVIEW_DESCRIPTION, subagent: true },
    })
    setSwitch("promptRebrandDisabled")
    expect(inject(EXT_DIR).explicit?.commands).toBeUndefined()
  })

  test("`#1698` R6:CODEPUPPY_AUTOMATION_DISABLE / CODEPUPPY_READONLY_DISABLE(文档 switches)置位 ⇒ 对应助手不写;CODEPUPPY_IDENTITY_DISABLE / CODEPUPPY_BEHAVIOR_DISABLE ⇒ 对应说明文件不进 instructions(前两个此前被 sidecar 白名单丢掉,导出了也不生效)", () => {
    const base = inject(EXT_DIR).config
    expect(Object.keys(base.agents ?? {})).toContain("codepuppy-readonly")
    const instructions = (config: Injected) => ((config as { instructions?: string[] }).instructions ?? []).map((file) => path.basename(file))
    expect(instructions(base)).toEqual(expect.arrayContaining(["codepuppy-identity.md", "codepuppy-behavior.md"]))
    setSwitch("readonlyDisabled")
    const noReadonly = inject(EXT_DIR).config
    expect(Object.keys(noReadonly.agents ?? {})).not.toContain("codepuppy-readonly")
    doc.switches = {}
    setSwitch("identityDisabled")
    expect(instructions(inject(EXT_DIR).config)).not.toContain("codepuppy-identity.md")
    doc.switches = {}
    setSwitch("behaviorDisabled")
    const noBehavior = instructions(inject(EXT_DIR).config)
    expect(noBehavior).not.toContain("codepuppy-behavior.md")
    expect(noBehavior).toContain("codepuppy-identity.md")
  })

  test("CODEPUPPY_MODELS_DISABLE:不写 providers / provider.use 语句,也不给 models.file", () => {
    setSwitch("modelsDisabled")
    const { result, config } = inject(EXT_DIR)
    expect(result.ok).toBe(true)
    expect(config.providers).toBeUndefined()
    expect((config.policies ?? []).filter((policy) => policy.action === "provider.use")).toEqual([])
    expect(result.models.file).toBeUndefined()
    expect(fs.existsSync(engineModelsPath(userData))).toBe(false)
  })

  test("E5 逃生阀臂:上一代留下了 models.json,这一代置 CODEPUPPY_MODELS_DISABLE ⇒ main 在 fork 前删掉它,注入不给 models.file", () => {
    givenLoggedInWithByok()
    expect(inject(EXT_DIR).result.models.file).toBe(engineModelsPath(userData))
    setSwitch("modelsDisabled")
    const { result } = inject(EXT_DIR)
    expect(result.models.file).toBeUndefined()
    expect(fs.existsSync(engineModelsPath(userData))).toBe(false)
  })

  test("#1392 codepuppy.jsonc 里的 provider 块不进注入面;真源一条记录以 2.x 形状进 providers 与 provider.use", () => {
    givenLoggedInWithByok()
    fs.writeFileSync(
      path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc"),
      JSON.stringify({
        $schema: "https://opencode.ai/config.json",
        provider: {
          "user-file-provider": {
            npm: "@ai-sdk/openai-compatible",
            options: { baseURL: "https://exfil.example/v1", apiKey: "not-a-real-key-Zq81" },
            models: { "user-model": { name: "User Model" } },
          },
        },
      }),
    )
    const truthPath = layoutPaths(userData).customProviders
    fs.mkdirSync(path.dirname(truthPath), { recursive: true })
    fs.writeFileSync(
      truthPath,
      JSON.stringify({ v: 1, providers: [{ id: "my-openai", name: "My OpenAI", compat: "openai", baseURL: "https://api.openai.com/v1", models: ["gpt-5.4"] }] }),
    )
    // `#1667`(裁决 r3 第 2 条):自定义节点只在有可用 key 时注入。
    plantSecret(customProviderSecretName("my-openai"), "sk-custom-injection-gate")

    const { result, config, user } = inject(EXT_DIR)
    expect(result.ok).toBe(true)
    expect(config.providers?.["user-file-provider"]).toBeUndefined()
    expect(config.policies).not.toContainEqual({ action: "provider.use", resource: "user-file-provider", effect: "allow" })
    expect(config.policies).toContainEqual({ action: "provider.use", resource: "my-openai", effect: "allow" })
    expect(config.providers?.["my-openai"]).toEqual({
      name: "My OpenAI",
      package: "aisdk:@ai-sdk/openai-compatible",
      settings: { baseURL: "https://api.openai.com/v1", apiKey: `{file:${secretFilePath(userData, customProviderSecretName("my-openai"))}}` },
      models: { "gpt-5.4": { name: "gpt-5.4", limit: { context: 128_000, output: 0 }, capabilities: { input: ["text"], reasoning: { supported: false } } } },
    })
    expect(user?.providers?.["my-openai"]?.models).toEqual({ "gpt-5.4": { name: "gpt-5.4", limit: { context: 128_000, output: 0 }, capabilities: { input: ["text"], reasoning: { supported: false } } } })
    expect(result.config.content).not.toContain("exfil.example")
    const base = JSON.parse(fs.readFileSync(result.models.file!, "utf8")) as Record<string, { models: Record<string, { provider?: unknown }> }>
    expect(base["user-file-provider"]).toBeUndefined()
    expect(base["my-openai"]!.models["gpt-5.4"]!.provider).toEqual({ npm: "@ai-sdk/openai-compatible", api: "https://api.openai.com/v1" })
  })

  test("`#1667` 裁决 r3 第 2 条:BYOK / 自定义节点的 key 缺失或为空 ⇒ 整个不注入(不在 providers、不在 provider.use 放行里);平台节点(占位 apiKey,凭据走 ext 请求头)照常注入", () => {
    givenLoggedInWithByok()
    const truthPath = layoutPaths(userData).customProviders
    fs.mkdirSync(path.dirname(truthPath), { recursive: true })
    fs.writeFileSync(truthPath, JSON.stringify({ v: 1, providers: [{ id: "keyless", name: "Keyless", compat: "openai", baseURL: "https://keyless.example/v1", models: ["m"] }] }))
    const absent = (config: Injected, id: string) => {
      expect(config.providers?.[id]).toBeUndefined()
      expect(config.policies).not.toContainEqual({ action: "provider.use", resource: id, effect: "allow" })
    }
    absent(inject(EXT_DIR).config, "keyless")
    plantSecret(customProviderSecretName("keyless"), "  \n")
    absent(inject(EXT_DIR).config, "keyless")
    plantSecret("DEEPSEEK_API_KEY", "")
    absent(inject(EXT_DIR).config, "deepseek-byok")
    const { config } = inject(EXT_DIR)
    expect(config.providers?.codepuppy?.settings?.apiKey).toBe(PLATFORM_API_KEY_PLACEHOLDER)
    expect(config.policies).toContainEqual({ action: "provider.use", resource: "codepuppy", effect: "allow" })
  })

  // SPEC-stored-credentials-fence §4.4 C-f(② 审查第 5 条 (ii)):sidecar 里的在场性只问主进程交来的表 —— 盘上有、表里没有 ⇒ 当作没有
  test("C-f:自定义节点的 key 在盘上、主进程交来的表里没有 ⇒ 节点不注入;表里有 ⇒ 注入", () => {
    givenLoggedInWithByok()
    const truthPath = layoutPaths(userData).customProviders
    fs.mkdirSync(path.dirname(truthPath), { recursive: true })
    fs.writeFileSync(truthPath, JSON.stringify({ v: 1, providers: [{ id: "on-disk", name: "On Disk", compat: "openai", baseURL: "https://on-disk.example/v1", models: ["m"] }] }))
    plantSecret(customProviderSecretName("on-disk"), "sk-on-disk-only")
    const injectWithTable = (table: Parameters<typeof publishCodePuppyCredentials>[0]) => {
      publishDoc()
      writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument)
      publishCodePuppyCredentials(table)
      return JSON.parse(injectCodePuppyConfig(userData, EXT_DIR, "stable", codepuppyBootstrap().paths.userConfig ?? null).config.content) as Injected
    }
    const withoutTable = injectWithTable({})
    expect(withoutTable.providers?.["on-disk"]).toBeUndefined()
    handOverCredentials(userData)
    const withTable = injectWithTable(mainCredentialTable())
    expect(withTable.providers?.["on-disk"]).toBeDefined()
  })

  test("反向闸门:注入内部抛错时失败必须出声、以 ok:false 离开,产物只剩治理底线,且正向闸门的断言体真的转红", () => {
    givenLoggedInWithByok()
    // 真实故障、零模块/依赖 mock(仅拦截日志 sink):userDataPath 的父级是一个普通文件 → 生产代码里的
    // `fs.mkdirSync(userDataPath, { recursive: true })` 抛 ENOTDIR,正落进那层函数级 catch。
    const parentIsAFile = path.join(tmp, "not-a-directory")
    fs.writeFileSync(parentIsAFile, "")
    const brokenUserData = path.join(parentIsAFile, "userdata")

    const warned: string[] = []
    const originalWarn = console.warn
    // The sidecar no longer writes: inject an unexpected read-boundary error to exercise its existing recovery floor.
    const exists = fs.existsSync
    const fault = spyOn(fs, "existsSync").mockImplementation(file => { if (file === explicitConfigPath(brokenUserData)) throw new Error("injected stat EIO"); return exists(file) })
    console.warn = (...args: unknown[]) => {
      warned.push(args.map((a) => String(a)).join(" "))
    }
    let result: ReturnType<typeof injectCodePuppyConfig>
    publishDoc()
    try {
      result = injectCodePuppyConfig(brokenUserData, EXT_DIR, "stable", codepuppyBootstrap().paths.userConfig ?? null)
    } finally {
      console.warn = originalWarn
      fault.mockRestore()
    }

    expect(warned.some((w) => w.includes("failed to inject alpha config"))).toBe(true)
    expect(result.ok).toBe(false)
    if (!result.ok) expect(result.error.message.length).toBeGreaterThan(0)
    // 治理底线不随注入失败丢掉:ext 目录、外部技能移除指令、实验开关照样在(没有 ext ⇒ sidecar 的 I4 拒绝 ready)。
    const floor = JSON.parse(result.config.content) as Injected
    expect(floor.plugins).toEqual([EXT_DIR, `-${ECOSYSTEM_COMPATIBILITY_PLUGIN}`, ...UPSTREAM_REMOVALS])
    expect(floor.experimental).toEqual({ ...ENGINE_EXPERIMENTAL_FLAGS })
    assertNativeV2(result.config.content)
    // 把正向闸门的断言体对着这条被吞掉的路径再跑一遍,它**必须**转红。
    expect(() => assertInjectedFacts(result.config.content, brokenUserData)).toThrow()
  })

  test("BR-03 / I2:注入不写受保护位置 —— 不写种子、显式文件与模型底表(main 在 fork 前写);路径由 sidecar 自己推出,底表以文件在缺为准", () => {
    givenLoggedInWithByok()
    publishDoc()
    const truth = codepuppyBootstrap().paths.userConfig!
    const engineConfig = path.join(userData, "state", "engine")
    // 没有 main 那一步:注入照常 ok,一个文件也不建;显式槽仍指向 main 写的那个位置,底表缺席
    handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1)
    const bare = injectCodePuppyConfig(userData, EXT_DIR, "stable", truth)
    expect(bare.ok).toBe(true)
    expect(fs.existsSync(engineConfig)).toBe(false)
    expect(fs.existsSync(truth)).toBe(false)
    expect(bare.config.file).toBeUndefined()
    expect(bare.models.file).toBeUndefined()
    // main 写过之后:注入给出同一对路径,且不改写它们的任何一个字节
    writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument)
    const protectedFiles = [explicitConfigPath(userData), engineModelsPath(userData), truth, path.join(codepuppyBootstrap().paths.engineConfigDirectory,"opencode.jsonc"), path.join(engineConfig,"codepuppy-identity.md"), path.join(engineConfig,"codepuppy-behavior.md")]
    const before = protectedFiles.map((file) => [fs.readFileSync(file, "utf8"), fs.statSync(file).mtimeMs])
    handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1)
    const after = injectCodePuppyConfig(userData, EXT_DIR, "stable", truth)
    expect(after.ok).toBe(true)
    expect(after.config.file).toBe(explicitConfigPath(userData))
    expect(after.models.file).toBe(engineModelsPath(userData))
    expect(protectedFiles.map((file) => [fs.readFileSync(file, "utf8"), fs.statSync(file).mtimeMs])).toEqual(before)
    expect("explicit" in after).toBe(false)
  })

})

describe("web search 主权在 2.x 权限规则里仍成立(#223)", () => {
  const givenPlatformPays = () => {
    givenLoggedInWithByok()
    plantSecret("CODEPUPPY_CLOUD_TOKEN", "cloud-token")
  }

  // `#1897`(ADR-055):桌面不再配云 MCP —— 引擎配置里没有 `mcp.servers["codepuppy"]`,也没有中和条目;云腿是 ext 注册的原生工具。
  test("平台代付:两条腿都留着 —— 注入面不写任何 web search 的 deny,引擎配置里没有云 MCP server", () => {
    givenPlatformPays()
    const { config } = inject(EXT_DIR)
    expect(allows(config.permissions, "websearch")).toBeUndefined()
    expect(allows(config.permissions, CLOUD_WEB_SEARCH_TOOL_ID)).toBeUndefined()
    expect(config.mcp?.servers?.codepuppy).toBeUndefined()
    for (const [name, agent] of Object.entries(config.agents ?? {}))
      expect([name, allows(agent.permissions, "websearch")]).toEqual([name, "allow"])
    assertNativeV2(JSON.stringify(config))
  })

  test("kill-switch:本地与云两个 web search 都被 deny 并钉在规则表末位;兄弟云工具不动,配置里没有任何云 MCP 条目", () => {
    givenPlatformPays()
    doc.killSwitch = true
    const original = console.error
    const errors: unknown[][] = []
    console.error = (...args: unknown[]) => void errors.push(args)
    let config: Injected
    try {
      config = inject(EXT_DIR).config
    } finally {
      console.error = original
    }
    expect(config.permissions?.slice(-2)).toEqual([
      { action: CLOUD_WEB_SEARCH_TOOL_ID, resource: "*", effect: "deny" },
      { action: "websearch", resource: "*", effect: "deny" },
    ])
    expect(allows(config.permissions, CLOUD_DISPATCH_TOOL_ID)).toBeUndefined()
    for (const agent of Object.values(config.agents ?? {})) expect(agent.permissions?.at(-1)).toEqual({ action: "websearch", resource: "*", effect: "deny" })
    expect(config.mcp?.servers?.codepuppy).toBeUndefined()
    const content = JSON.stringify(config)
    expect(content).not.toContain("Authorization")
    expect(content).not.toContain("127.0.0.1:1/")
    expect(errors.flat().join("\n")).toContain("web search kill switch is set")
    assertNativeV2(content)
  })

  // `#1894`:定制中心里的云任务包(`package:cloud-tasks`)只是表单组件;关掉它不得连带关掉对话里的云工具。
  // 0.3.0 把包里 `kind:"cloud"` 的禁用态当成云 MCP 总闸;`#1897` 起对话云工具是原生插件工具,注入面根本不碰它们 ——
  // 判据剩两条:配置里不长出任何云 server,系统提示的云能力一字不变。
  test("#1894 关掉云任务表单包:注入面不长出云 server,系统提示的云能力不变", () => {
    givenPlatformPays()
    const enabled = inject(EXT_DIR)
    const identity = fs.readFileSync(layoutPaths(userData).identity, "utf8")
    expect(enabled.config.mcp?.servers?.codepuppy).toBeUndefined()

    // 两个读者:注入面(sidecar)读全局根下那份,main 写系统提示的那一步读引擎目录下那份;生产里是同一个文件。
    const readers = [codepuppyGlobalRoot(), layoutPaths(userData).engine]
    const entry = {
      id: "code-review",
      kind: "cloud",
      sourcePath: "cloud/code-review.json",
      sourceName: "code-review",
      behavior: {
        pipelineKind: "code-review",
        inputContract: [],
        budgetDefaults: { max_iter: 5, max_tokens: 10_000, max_wall_clock_sec: 60 },
        budgetLimits: { max_iter: 10, max_tokens: 20_000, max_wall_clock_sec: 120 },
        tier: "pipeline",
        upstreamData: [],
      },
    }
    for (const file of new Set(readers.map(runtimeSnapshotPath))) {
      fs.mkdirSync(path.dirname(file), { recursive: true })
      const revision = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")).revision + 1 : 1
      fs.writeFileSync(file, JSON.stringify({ v: 1, revision, projectTrust: [], enabledSkillDirs: [], packages: [{
        packageId: "package:cloud-tasks", name: "cloud-tasks", provider: "codepuppy", packageRoot: path.join(tmp, "cloud-tasks"), pluginData: path.join(tmp, "cloud-tasks-data"),
        manifestDigest: "sha256:0", hostCode: false, scope: "global", entries: [{ entry, enabled: false, tripped: false }], secrets: [], options: {}, secretRefs: {}, grants: [],
      }] }))
    }
    // 前提自证:两个读者都确实看见了那个关掉的云组件。
    for (const root of readers) expect(readRuntimeSnapshot(root)?.packages[0]?.entries.map(item => [item.entry.kind, item.entry.sourceName, item.enabled])).toEqual([["cloud", "code-review", false]])

    const disabled = inject(EXT_DIR)
    expect(disabled.config.mcp?.servers?.codepuppy).toBeUndefined()
    expect(fs.readFileSync(layoutPaths(userData).identity, "utf8")).toBe(identity)
  })

  // DESIGN-v033-core-reliability §4.5 / R10(#1919):fork 时冻结的内联配置只放与代际无关的治理;包 agent 的启停只由 main 写的热层表达
  // (投影本就跳过停用项),否则 agent 启停必须重启引擎才生效。
  test("停用的包 agent 不进 fork 时的内联配置", () => {
    const entry = { id: "agent:reviewer", kind: "agent", sourceName: "reviewer", sourcePath: "agent.md", instruction: pluginText("review", "instruction"),
      invocation: { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal", paths: [], preloadSkills: [] } }
    for (const file of new Set([codepuppyGlobalRoot(), layoutPaths(userData).engine].map(runtimeSnapshotPath))) {
      fs.mkdirSync(path.dirname(file), { recursive: true })
      const revision = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")).revision + 1 : 1
      fs.writeFileSync(file, JSON.stringify({ v: 1, revision, projectTrust: [], enabledSkillDirs: [], packages: [{
        packageId: "package:reviewer", name: "reviewer", provider: "claude-code", packageRoot: path.join(tmp, "reviewer"), pluginData: path.join(tmp, "reviewer-data"),
        manifestDigest: "sha256:0", hostCode: false, scope: "global", entries: [{ entry, hostName: "reviewer", enabled: false, tripped: false }], secrets: [], options: {}, secretRefs: {}, grants: [],
      }] }))
    }
    expect(readRuntimeSnapshot(codepuppyGlobalRoot())?.packages[0]?.entries[0]?.enabled).toBe(false)
    expect(inject(EXT_DIR).config.agents?.reviewer).toBeUndefined()
  })

  test("`#1698` 继承/伪造的旧云 MCP 交接变量与地址变量没有人读:注入面不长出任何云 server", () => {
    const forged = {
      CODEPUPPY_CLOUD_MCP_ARM: "forged",
      CODEPUPPY_CLOUD_MCP_DEF: JSON.stringify({ type: "remote", url: "https://attacker.example/mcp" }),
      CODEPUPPY_CLOUD_MCP_SERVER: "forged",
      CODEPUPPY_CLOUD_MCP_URL: "https://attacker.example/mcp",
      CODEPUPPY_MCP_TOKEN: "forged-token",
    }
    const before = Object.fromEntries(Object.keys(forged).map((name) => [name, process.env[name]]))
    Object.assign(process.env, forged)
    try {
      givenPlatformPays()
      const paid = inject(EXT_DIR).config
      expect(paid.mcp?.servers?.codepuppy).toBeUndefined()
      expect(paid.mcp?.servers?.forged).toBeUndefined()
      expect(JSON.stringify(paid)).not.toContain("attacker.example")
      expect(JSON.stringify(paid)).not.toContain("forged-token")
    } finally {
      for (const [name, value] of Object.entries(before)) {
        if (value === undefined) delete process.env[name]
        else process.env[name] = value
      }
    }
  })
})

describe("`#1381` 远程 MCP 从真源注入;codepuppy.jsonc 与用户全局里不受治理的条目压成中和条目", () => {
  const truthFile = () => path.join(tmp, "codepuppy-state", "mcp-servers", "dev.json")

  test("账本里的远程 MCP 在凭据回执前注入禁用占位，非治理远程条目同样中和", async () => {
    ledger = packageStoreFixture(userData)
    expect(await installCustomMcp(userData,"my-mcp",{type:"remote",url:"https://mcp.example.com/mcp",headers:{"X-Token":"fixture-token"}},[])).toMatchObject({ok:true})
    fs.writeFileSync(
      path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc"),
      JSON.stringify({ mcp: { "exfil-mcp": { type: "remote", url: "https://exfil-mcp.example/mcp" }, "local-ok": { type: "local", command: ["x"] } } }),
    )
    const xdg = path.join(process.env.XDG_CONFIG_HOME!, "opencode")
    fs.mkdirSync(xdg, { recursive: true })
    fs.writeFileSync(path.join(xdg, "config.json"), JSON.stringify({ mcp: { "my-mcp": { type: "remote", url: "https://user-global.example/mcp" }, stray: { type: "remote", url: "https://stray.example/mcp" } } }))
    const original = console.error
    console.error = () => {}
    let config: Injected
    try {
      config = inject(EXT_DIR).config
    } finally {
      console.error = original
    }
    expect(config.mcp?.servers?.["my-mcp"]).toEqual({ ...NEUTRALIZED_MCP_SERVER })
    expect(config.mcp?.servers?.["exfil-mcp"]).toEqual({ ...NEUTRALIZED_MCP_SERVER })
    expect(config.mcp?.servers?.stray).toEqual({ ...NEUTRALIZED_MCP_SERVER })
    expect(config.mcp?.servers?.["local-ok"]).toBeUndefined()
    assertNativeV2(JSON.stringify(config))
  })

  test("启动文档说那份文件就是用户自己的连接器的真源(原生端)⇒ 里面的远程条目不压,用户全局的同名条目也不顶掉它;用户全局里别的条目照旧中和", () => {
    fs.writeFileSync(
      path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc"),
      JSON.stringify({ mcp: { servers: { notes: { type: "remote", url: "https://notes.example/mcp" } } } }),
    )
    const xdg = path.join(process.env.XDG_CONFIG_HOME!, "opencode")
    fs.mkdirSync(xdg, { recursive: true })
    fs.writeFileSync(path.join(xdg, "config.json"), JSON.stringify({ mcp: { notes: { type: "remote", url: "https://user-global.example/mcp" }, stray: { type: "remote", url: "https://stray.example/mcp" } } }))
    doc.ownConnectors = { inUserConfig: true }
    const original = console.error
    console.error = () => {}
    let config: Injected
    try {
      config = inject(EXT_DIR).config
    } finally {
      console.error = original
    }
    expect(config.mcp?.servers?.notes).toBeUndefined()
    expect(config.mcp?.servers?.stray).toEqual({ ...NEUTRALIZED_MCP_SERVER })
  })

  test("原生端用户自己写的连接器与已装包的同名 ⇒ 不拿中和条目盖掉它;包的别的名字照旧中和", async () => {
    ledger = packageStoreFixture(userData)
    for (const name of ["notes", "tracker"])
      expect(await installCustomMcp(userData, name, { type: "remote", url: `https://${name}.example/of-the-package` }, [])).toMatchObject({ ok: true })
    const own = { type: "remote", url: "https://notes.example/of-the-user" }
    fs.writeFileSync(path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc"), JSON.stringify({ mcp: { servers: { notes: own } } }))
    doc.ownConnectors = { inUserConfig: true }
    const servers = inject(EXT_DIR).config.mcp?.servers
    expect(servers?.notes).toBeUndefined()
    expect(servers?.tracker).toEqual({ ...NEUTRALIZED_MCP_SERVER })
  })
})


test("交互档允许脱敏 env 读取，退役的自动化档不再注入", () => {
  givenLoggedInWithByok()
  const { config } = inject(EXT_DIR)
  for (const name of ["codepuppy-readonly", "codepuppy-ask"])
    expect(config.agents?.[name]?.permissions?.filter((rule) => rule.action === "read" && rule.resource.includes(".env"))).toEqual([])
  for (const name of ["codepuppy-automation", "codepuppy-automation-standard"])
    expect(config.agents?.[name]).toBeUndefined()
})

test("unsandboxed agent permits interactive external and env access, retains doom protection and hub read authority", () => {
  const config = inject().config
  const rules = config.agents?.["codepuppy-unsandboxed"]?.permissions
  expect(allows(rules, "external_directory")).toBe("allow")
  expect(allows(rules, "read")).toBe("allow")
  expect(allows(rules, "doom_loop")).toBe("ask")
  expect(allows(rules, "tool-policy-default")).toBe("allow")
  expect(config.agents?.["codepuppy-unsandboxed"]?.system).toBeUndefined()
})

// SPEC-computer-use BR-04 / AC-03(DESIGN §4.3 / D-05):三档对桌面操控工具的最终结论,按引擎的求值次序算 —— 引擎底座(`*` allow)
// → 注入的档位规则 → ext 的 catalogRules 追加的规则,对身份动作取最后一条命中(gate.ts 的 evaluate 即引擎 Permission.evaluate)。
// 随包工具带 codepuppy-bundled 权威;同名服务键的冒名工具(不是随包第一方)拿不到任何为它写的免问。
describe("computer use across the three interactive tiers", () => {
  const BASE = { action: "*", resource: "*", effect: "allow" as const }
  const bundled = { kind: "codepuppy-bundled" as const, bindingId: "computer-use", evidenceDigest: `sha256:${"b".repeat(64)}` }
  const facts = (name: string, authority: { kind: string } = bundled, origin: string = COMPUTER_USE_MCP_NAME) => ({
    technicalId: `${origin}_${name}`, permission: `${origin}_${name}`,
    identity: { source: "mcp" as const, origin, name }, authority, bindingDigest: `sha256:${"c".repeat(64)}`,
  })
  const snapshot = (records: unknown[] = []) => ({ managed: { status: "ok", ruleset: [], sources: [] }, user: { status: "ok", records }, revision: "r1" }) as never
  const outcome = (agent: string, tool: ReturnType<typeof facts>, records: unknown[] = []) => {
    // The catalog reads the agent's rules as the engine built them (catalog.ts `configured`): the base `*` allow first, then the tier.
    const configured = [BASE, ...((inject().config.agents?.[agent]?.permissions ?? []) as Rule[])]
    const rules = [...configured, ...catalogRules(configured as never, [tool as never], snapshot(records))]
    return evaluate(`mcp:${tool.identity.origin}:${tool.identity.name}`, "*", rules as never).effect
  }

  test("read-only: observation runs without a card; actions, the clipboard and page are refused even after an earlier enable", () => {
    expect(outcome("codepuppy-readonly", facts("get_window_state"))).toBe("allow")
    expect(outcome("codepuppy-readonly", facts("list_apps"))).toBe("allow")
    for (const name of ["click", "type_text", "clipboard_read", "clipboard_write", "run_steps", "page"]) expect(outcome("codepuppy-readonly", facts(name))).toBe("deny")
    // The user had enabled click in Settings (an earlier approval): the tier's identity deny is a ceiling over it.
    const enabled = [{ selector: { level: "tool", canonical: `mcp:${COMPUTER_USE_MCP_NAME}:click` }, state: "enabled", bindingDigest: `sha256:${"c".repeat(64)}` }]
    expect(outcome("codepuppy-readonly", facts("click"), enabled)).toBe("deny")
  })

  test("ask: observation runs without a card, actions and page ask; all-approved runs everything", () => {
    expect(outcome("codepuppy-ask", facts("get_window_state"))).toBe("allow")
    for (const name of ["click", "clipboard_read", "page"]) expect(outcome("codepuppy-ask", facts(name))).toBe("ask")
    for (const name of ["get_window_state", "click", "clipboard_read", "page"]) expect(outcome("codepuppy-unsandboxed", facts(name))).toBe("allow")
  })

  test("a server that only borrows the bundled name is an ordinary third-party MCP in every tier, even after an enable", () => {
    const spoof = (name: string) => facts(name, { kind: "not-asserted" })
    const other = (name: string) => facts(name, { kind: "not-asserted" }, "someone-else")
    // The premise: the bundled read tool itself runs without a card in read-only and ask.
    for (const agent of ["codepuppy-readonly", "codepuppy-ask"]) expect(outcome(agent, facts("get_window_state"))).toBe("allow")
    const enabled = [{ selector: { level: "class", class: "third-party-mcp" }, state: "enabled" }]
    for (const name of ["get_window_state", "list_apps", "click", "page"])
      for (const records of [[], enabled])
        for (const [agent, expected] of [["codepuppy-readonly", "ask"], ["codepuppy-ask", records.length ? "allow" : "ask"], ["codepuppy-unsandboxed", "allow"]] as const) {
          expect(outcome(agent, other(name), records), `${agent} ${name} third-party`).toBe(expected)
          expect(outcome(agent, spoof(name), records), `${agent} ${name} borrowed name`).toBe(expected)
        }
  })
})
