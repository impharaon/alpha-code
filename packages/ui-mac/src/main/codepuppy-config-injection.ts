import { readRuntimeSnapshot } from "../shared/extension-runtime-snapshot-read"
import { layoutPaths } from "./user-data-layout"
// #607:注入组合体的执行级可测面。injectCodePuppyConfig 与 materializeV2EngineConfig 从
// sidecar.ts 逐字搬来(含那层函数级 catch)。#613:catch 仍在(裸崩溃是票面明令禁止的另一种谎),
// 但失败不再只是进程内一行 warn —— 结果作为返回值交给 sidecar.ts,随 ready IPC 上报 main,
// 由终态生产者发布 "injection-failed"(与 ready/failed 并列,见 sidecar-generation.ts)。
//
// 为什么必须单独成模块:sidecar.ts 的第一个 import 就是 `node:module` 的 registerHooks
// (ADR-006 的 TS 解析桥),bun 1.3.14 未实现该 API —— 错误发生在 import 语句上,stub 任何东西
// 都救不了;其后顶层还有 `const parentPort = getParentPort()`,在非 utility process 中必抛。
// 于是「注入是否真的跑起来」全仓零覆盖,而函数级 catch 会把内部任何抛错静默吞掉
// (可见症状只是「模型全灰/正在同步」,2026-07-24 事故的表现)。抽出后本模块对 parentPort /
// registerHooks 零依赖,测试可 import 并**真实执行生产 composition**(codepuppy-config-injection.test.ts:
// 正向闸门锁 model/enabled_providers/provider/三个 alpha agent/{file:} ref,反向闸门锁 catch 的
// 真实爆炸半径 + 失败必须出声)。


import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { ASK_AGENT, READONLY_AGENT, UNSANDBOXED_AGENT } from "../shared/permission-tier"
import { AUTOMATION_DEFAULTS } from "../shared/automation-types"
import * as fs from "node:fs"
import * as path from "node:path"
// `#1299`(REQ-157):三个 alpha agent 的 description / prompt 是 alpha 的字,住在零依赖的
// codepuppy-agents.ts,由 packages/ext 的登记簿 import 并声明上限;这里只取,不再内联字面量。
import { CODEPUPPY_AGENT_TEXT } from "./codepuppy-agents"
import { buildCodePuppyModelConfig, engineModelConfig } from "./codepuppy-models"
import { applyWebSearchDenies } from "./cloud-web-search"
// SPEC-stored-credentials-fence C-f:平台模型凭据在 sidecar 里只问主进程交来的进程内凭据表。
import { codepuppyCredential } from "@opencode/util/codepuppy-credentials"
import { codepuppyGlobalRoot, codepuppyJsoncPath } from "./engine-config-truth"

import { injectMcpDefaultDeny, NEUTRALIZED_MCP_SERVER } from "./mcp-default-deny"




import type { ChannelName } from "./catalog-channels"

import { publishProviderAllowList } from "../../../ext/src/provider-allow"
import { engineModelsPath, explicitConfigPath } from "./engine-config-inputs"
import { TIER_READ_ONLY_RESOURCES } from "../../../ext/src/hub-tools"

// Inject alpha-code's customizations into opencode via OPENCODE_CONFIG_CONTENT. This env var is
// MERGED with the user's global/project config — it does NOT replace it (opencode config.ts
// loads global config unconditionally and merges this as a "local" source), so untouched fields
// (auth, other instructions) are preserved. We layer two independent, separately-gated pieces:
//
// `#1698` G3: every switch below is read from the published bootstrap document (`switches.*`; main reads the operator
// variable named in parentheses once and writes the document). The injection has no no-document mode: the sidecar publishes
// the document before it runs, and tests publish one through the fixture.
//
//   1. Brand identity (CODEPUPPY_IDENTITY_DISABLE): a global instruction file written to
//      userDataPath (stable absolute path in both dev and the packaged .app) added to
//      `instructions`, so the agent calls itself "alpha-code". Now also carries per-session
//      capability facts (websearch / cloud dispatch) — see buildCodePuppyIdentity(caps). Behavior-neutral.
//   1b. Response guidance (CODEPUPPY_BEHAVIOR_DISABLE): a SEPARATE instruction file (codepuppy-behavior.ts)
//      that deliberately tunes agent behavior (Tier-3, ADR-015). Gated independently of identity and
//      carries a drift caveat — re-validate after every upstream prompt bump.
//   2. Curated model menu (CODEPUPPY_MODELS_DISABLE): provider allowlist + per-provider model
//      whitelist + custom/ALPHA gateways + default model. See codepuppy-models.ts for the shape and
//      the {env:VAR} key story.
//
//   4. B6(=G1):@codepuppy/ext 装载 —— main 解析好的自包含 bundle 绝对路径合并进 V1 `plugin`
//      (单数键,见 opencode-config-v1-schema)数组,保留用户自己的 plugin 列表。zod 跨实例路径
//      (ADR-006 caveat)的运行时证明 = codepuppy_ping 出现在工具表且能执行(真机批核验)。

// #613:注入失败的可上报形态(结构化,可过 IPC)。爆炸半径随抛点而异:最早(identity mkdir)
// = 整份注入丢失(OPENCODE_CONFIG_CONTENT / OPENCODE_CONFIG_DIR 双双缺席);最晚(v2 桥,
// R1 Blocker 1)= v1 已写出、但 picker 唯一读取的 v2 目录缺席。两端的用户可见症状同为
// 模型全灰,故一律 {ok:false} 上报 —— 不存在「可忽略的局部降级」。
export type CodePuppyConfigInjectionFailure = { message: string; stack?: string }
/**
 * `#1667`(#1662 L5,基线 §2.7):注入产物不再写进环境变量 —— H1 下引擎核心不读 `OPENCODE_CONFIG_CONTENT` /
 * `OPENCODE_CONFIG` / `OPENCODE_MODELS_PATH`(读它们的是不在路径上的上游 CLI 宿主)。结果里带着 sidecar 要放进
 * `start()` 选项的三样:`config.content`、`config.file`、`models.file`(engine-server-options.ts)。
 */
export type CodePuppyConfigInjectionOutput = {
  /**
   * `config.file` 是 main 在 fork 前合成的显式文件(engine-explicit-config.ts 的 writeEngineConfigForFork);注入失败时显式槽直接给用户的
   * codepuppy.jsonc。SPEC-engine-config-fence BR-03:本模块不写这两个文件、不写种子,只用同一对路径函数推出它们。
   */
  config: { content: string; file?: string }
  /** main 写了模型底表才有(它在这一代没有底表时删掉旧文件,围栏内建不出它 ⇒ 「文件在」= 这一代有底表)。 */
  models: { file?: string }
}

export type CodePuppyConfigInjectionResult = CodePuppyConfigInjectionOutput &
  ({ ok: true } | { ok: false; error: CodePuppyConfigInjectionFailure })

// `#1667`(#1662 L5,清点表 C2,接口文档 I9):注入直接写 OpenCode 2 的配置键(`packages/schema/src/config.ts` 的 `Config.Info`),
// 不靠上游 normalize 的旧键兼容层(带诊断、语义不保证一一对应)。判据:codepuppy-config-injection.test.ts 用上游的
// normalize 与 `Config.Info` 解码这份产物,零诊断、零改写。
type PermissionRule = { action: string; resource: string; effect: "allow" | "deny" | "ask" }
type EngineAgent = {
  description?: string
  hidden?: boolean
  mode?: "primary" | "subagent" | "all"
  system?: string
  disabled?: boolean
  permissions?: PermissionRule[]
}
type EngineConfig = {
  $schema: string
  plugins: string[]
  experimental: Record<string, boolean>
  instructions?: string[]
  model?: string
  providers?: Record<string, unknown>
  policies?: Array<{ action: string; resource: string; effect: "allow" | "deny" }>
  agents?: Record<string, EngineAgent>
  permissions?: PermissionRule[]
  mcp?: { servers?: Record<string, unknown> }
}

/** 内置插件 `opencode.config.compatibility` 是 `.claude` 与 `.agents` 两类技能根的唯一装载者(裁决书 N3)。 */
export const ECOSYSTEM_COMPATIBILITY_PLUGIN = "opencode.config.compatibility"

/**
 * I-46(INT-upstream-upgrade-readiness,owner U-21 批准的 Scope 14 主权策略):OpenCode 自带的模型来源与只服务上游产品的插件,
 * Code Puppy 的引擎一个都不装 —— 模型与服务商只来自 Code Puppy 的目录与 BYOK 目录(codepuppy-models.ts 的投影)。
 *   · 29 个服务商插件 = 上游 `ProviderPlugins`(core/src/plugin/provider.ts)除 `opencode.provider.opencode` 外的全部。平台节点、
 *     BYOK 与自定义节点都写成 `aisdk:` 包,由 `opencode.provider.dynamic` 装载,不用其中任何一个。
 *   · `opencode.models.dev`:把 models.dev 目录(随包快照、远程拉取或 `models.file`)变成服务商与登录方式的唯一插件。
 *   · `opencode.wellknown`:well-known 远程配置来源(ADR-047 决策 4:Code Puppy 不用)。
 *   · `opencode.browser`:上游桌面界面的浏览器附着。
 *   · `opencode.skill`:上游自带的 `skill://opencode` / `skill://report` 两份技能(#1994 §4.1.3:蒸馏进 Code Puppy 第一方技能,
 *     闭集账本 upstream-perception-dispositions.ts 记为 retire)。
 * `opencode.provider.opencode` 不在表里:上游把它列为 guarded,移除指令对它不生效(core/src/plugin/internal.ts 的 `guarded`)。
 * 表与上游清单逐条相同由 codepuppy-config-injection.test.ts 判,上游加减一个服务商插件即红。
 */
export const UPSTREAM_ONLY_PLUGINS = [
  "opencode.provider.amazon.bedrock",
  "opencode.provider.azure",
  "opencode.provider.cerebras",
  "opencode.provider.chatgpt",
  "opencode.provider.cloudflare.ai.gateway",
  "opencode.provider.cloudflare.workers.ai",
  "opencode.provider.databricks",
  "opencode.provider.digitalocean",
  "opencode.provider.github.copilot",
  "opencode.provider.gitlab",
  "opencode.provider.google.vertex",
  "opencode.provider.kilo",
  "opencode.provider.llmgateway",
  "opencode.provider.lmstudio",
  "opencode.provider.modal",
  "opencode.provider.neon",
  "opencode.provider.nvidia",
  "opencode.provider.ollama",
  "opencode.provider.snowflake.cortex",
  "opencode.provider.openai",
  "opencode.provider.openai-context-caps",
  "opencode.provider.openrouter",
  "opencode.provider.poe",
  "opencode.provider.prompt-cache-key",
  "opencode.provider.sap.ai.core",
  "opencode.provider.vllm",
  "opencode.provider.xai",
  "opencode.provider.zenmux",
  "opencode.provider.claude-agent",
  "opencode.models.dev",
  "opencode.wellknown",
  "opencode.browser",
  "opencode.skill",
] as const

/**
 * #1994 §4.1.2:无人值守档拒绝的自修改工具 —— 上游 `schedule/check.ts` 的 FORBIDDEN_CODE_TOOLS,换成 ext 归口后的 `codepuppy_*` 名。
 * `worktree_remove` 的动作名是 `edit`(上游 options.permission),只读档的 edit deny 已经盖住它;写入档放行 edit,它随之放行。
 */
export const AUTOMATION_SELF_MODIFYING_TOOLS = [
  "codepuppy_schedule_create",
  "codepuppy_schedule_pause",
  "codepuppy_schedule_resume",
  "codepuppy_schedule_delete",
  "codepuppy_session_move",
  "codepuppy_session_rename",
  "codepuppy_worktree_create",
  "codepuppy_worktree_remove",
] as const

/**
 * 正式渠道下 Code Puppy 对 2.x 五个实验开关的显式取值(裁决书 OOR-1:注入层压在项目与全局之上,显式值压过用户
 * `opencode.json` 的 `experimental.*` / `all_flags`)。`todo` 打开:会话页的任务清单卡要它(编排器 2026-11-09 裁决 U1,
 * #1668 评论 6736872128,可撤回);其余四个固定关。
 */
export const ENGINE_EXPERIMENTAL_FLAGS = {
  todo: true,
  schedules: false,
  media_blob: false,
  artifacts: false,
  background_compaction: false,
} as const

/**
 * 不论注入成败都要在的治理底线:
 *   · `plugins`:ext 的插件**目录**(2.x 只装目录形式的本地插件,接口文档 I2);外加移除指令 `-opencode.config.compatibility`
 *     —— S6 的唯一机制(裁决书 N3):不继承用户的 `~/.claude` / `~/.agents` / 项目 `.agents` 技能。逃生开关
 *     `CODEPUPPY_ECOSYSTEM_INHERIT=1`(启动文档 `switches.ecosystemInherit`)置位时不写移除指令(ADR-024 §5,整机恢复上游继承)。
 *     再加 UPSTREAM_ONLY_PLUGINS 的移除指令(I-46),无逃生开关;注入失败时也写,上游目录不因失败回来。
 *   · `experimental`:五个实验开关的显式值(见上)。
 */
function governanceFloor(extPluginPath: string | undefined, ecosystemInherit: boolean): Pick<EngineConfig, "plugins" | "experimental"> {
  return {
    plugins: [
      ...(extPluginPath ? [extPluginPath] : []),
      ...(ecosystemInherit ? [] : [`-${ECOSYSTEM_COMPATIBILITY_PLUGIN}`]),
      ...UPSTREAM_ONLY_PLUGINS.map((id) => `-${id}`),
    ],
    experimental: { ...ENGINE_EXPERIMENTAL_FLAGS },
  }
}

/**
 * 把「动作 → 效果 | { 资源模式: 效果 }」的有序表展开成 2.x 的 `Permission.Ruleset`(有序数组,求值取最后一条命中)。
 * 动作名一律用 2.x 的工具名(`shell` / `subagent`,不是 v1 的 `bash` / `task`;I9)。
 */
/**
 * #1897(AC-09,D-11):交互档里不问的只读工具(随包助手的查找 / 状态、`codepuppy_access`、免费的云状态查询),名单唯一权威在
 * ext `hub-tools.ts`。`readOnlyAllow` 写成身份轴动作,`readOnlyTier` 写在档位伪动作上;付费云工具不在其列。
 */
const readOnlyAllow = TIER_READ_ONLY_RESOURCES.map((resource): [string, "allow"] => [resource, "allow"])
const readOnlyTier = Object.fromEntries(TIER_READ_ONLY_RESOURCES.map((resource) => [resource, "allow" as const]))

function rules(table: Array<[string, PermissionRule["effect"] | Record<string, PermissionRule["effect"]>]>): PermissionRule[] {
  return table.flatMap(([action, value]) =>
    typeof value === "string"
      ? [{ action, resource: "*", effect: value }]
      : Object.entries(value).map(([resource, effect]) => ({ action, resource, effect })),
  )
}

export function injectCodePuppyConfig(
  userDataPath: string,
  extPluginPath: string | undefined,
  registryChannel: ChannelName | undefined,
  /**
   * `#1698`:当前环境的 codepuppy.jsonc;`null` = REQ-059 逃生阀置位,不给引擎这份文件。sidecar 传启动文档的 `paths.userConfig`
   * (main 构建时已按逃生阀判过)。
   */
  userConfig: string | null,
): CodePuppyConfigInjectionResult {
  // `#1698`:平台地址、默认模型覆盖、云 MCP 定义、kill-switch、各个开关、出厂技能目录与引擎全局配置目录都来自本进程已发布的启动文档
  // (sidecar 在注入之前发布);没有发布 ⇒ 抛(结构性缺陷,sidecar 的 start() 照常报错退出)。
  const bootstrap = codepuppyBootstrap()
  let file: string | undefined
  try {
    // REQ-059 G1:引擎经显式槽加载当前环境的 codepuppy.jsonc(mcp/plugin/治理键)。全新机器上的种子 {$schema} 由 main 在 fork 前写
    // (SPEC-engine-config-fence BR-03,engine-explicit-config.ts writeEngineConfigFiles)。逃生阀置位(userConfig 为 null)不注入
    // (回 REQ-018 home walk 行为,ext-config 写入目标也随之回退,两侧一致 —— 两侧读的是 main 的同一次判定,`#1698`)。
    if (userConfig !== null && fs.existsSync(explicitConfigPath(userDataPath, bootstrap.purpose))) file = explicitConfigPath(userDataPath, bootstrap.purpose)

    const config: EngineConfig = { $schema: "https://opencode.ai/config.json", ...governanceFloor(extPluginPath, bootstrap.switches.ecosystemInherit) }
    // ADR-009 B2 / ADR-046 D1 的能力总闸:main 判一次写进启动文档(webSearch.killSwitch),ext 的最终闸读的是同一个值。
    // #1897(ADR-055):桌面不再注入云 MCP;云工具是 ext 注册的原生工具,在不在场只看主进程推来的云能力就绪态。
    const killSwitch = bootstrap.webSearch.killSwitch
    // 只记录本轮函数自己新放进 mcp 的名字;继承来的 OPENCODE_CONFIG_CONTENT 不是治理授权。
    const injectedMcpNames = new Set<string>()

    // `#1698` G3:开关来自启动文档
    const switches = bootstrap.switches
    const wantIdentity = !switches.identityDisabled
    const wantBehavior = !switches.behaviorDisabled
    // ADR-053: main wrote these documents before fork; the fenced sidecar only consumes their paths.
    config.instructions = [
      ...(Array.isArray(config.instructions) ? config.instructions : []),
      ...(wantIdentity ? [layoutPaths(userDataPath).identity] : []),
      ...(wantBehavior ? [layoutPaths(userDataPath).behavior] : []),
    ]

    // REQ-063:`<current-environment-root>/instructions/*.md` = 用户经导入门转换的全局指令(如 ~/.claude/CLAUDE.md
    // 快照)。存在即注入 —— 它们只在用户显式「导入」后出现,是 alpha 原生资产(非继承通道)。
    try {
      const instrDir = layoutPaths(userDataPath).instructions
      const imported = fs.existsSync(instrDir)
        ? fs
            .readdirSync(instrDir)
            .filter((f) => f.endsWith(".md"))
            .sort()
            .map((f) => path.join(instrDir, f))
        : []
      if (imported.length) {
        const instructions: string[] = Array.isArray(config.instructions) ? config.instructions : []
        for (const f of imported) if (!instructions.includes(f)) instructions.push(f)
        config.instructions = instructions
      }
    } catch {
      /* unreadable dir → skip (imported instructions simply stay dark this fork) */
    }

    const models = buildCodePuppyModelConfig(userDataPath, {
      baseURL: bootstrap.platform.modelProxyBaseURL,
      defaultModel: bootstrap.platform.defaultModelOverride,
      disabled: switches.modelsDisabled,
      credential: codepuppyCredential, // C-f:sidecar 里只问表
    })
    if (models) {
      // `#1667`:同一份投影,写成 2.x 的 `providers` / `policies`(`provider.use`)/ `model`(codepuppy-models.ts engineModelConfig)。
      // `policies` 写两处:显式文件那份(main 在 fork 前按同一份启动文档算)比项目配置先加载、项目里的 allow 盖不过(第一层);内联这份是第二层。
      const engine = engineModelConfig(models)
      config.providers = engine.providers
      config.policies = engine.policies
      if (engine.model) config.model = engine.model
      // `#1662`:同一份放行集合交给 ext 在供应商表上再执行一次 —— 全局配置目录在显式文件之前载入,它的放行句压得过上面的策略
      // (packages/ext/src/provider-allow.ts)。`#1698` R30:经进程内交接发布(冻结、不进环境),sidecar 里注入与引擎、ext 同进程。
      publishProviderAllowList(engine.policies.filter((policy) => policy.effect === "allow").map((policy) => policy.resource))
    } else publishProviderAllowList(undefined)

    //   4b / 4c. 显式文件的 `skills`(出厂技能目录 + 已启用技能当前那一代 + 项目技能目录)与出厂 /init、/review 由 main 在 fork 前写、
    //       main 的监听在翻代 / 新装 / 停用时重写(engine-explicit-config.ts writeEngineConfigForFork / watchExplicitSources)。

    //   5. 自动化 readonly agent(REQ-021 A1.5 / ADR-022)。无人值守执行的硬前提 = 零 ask:
    //      permission 静态配死(V1 schema:pattern→action 对象,agent 级合并),不依赖运行时弹窗。
    //      read 全放但 *.env* 保持 deny(密钥文件不进上下文);edit/bash/外部目录一律 deny;
    //      question deny(无人在场没人答);doom_loop deny(异常循环直接断)。逃生:CODEPUPPY_AUTOMATION_DISABLE。
    if (!switches.automationDisabled) {
      config.agents = {
        ...config.agents,
        [AUTOMATION_DEFAULTS.agent]: {
          description: CODEPUPPY_AGENT_TEXT[AUTOMATION_DEFAULTS.agent].description,
          // REQ-055:对选择器隐藏(上游 agent 原生 hidden 字段,仅影响可见列表;调度器按名 prompt 不受影响)
          hidden: true,
          mode: "primary",
          system: CODEPUPPY_AGENT_TEXT[AUTOMATION_DEFAULTS.agent].prompt,
          permissions: rules([
            // #1897:只读工具的档位豁免照写;无人值守判定读的是类默认,不读档位豁免(只读档仍拒,P3)。
            ["tool-policy-default", { "*": "ask", ...readOnlyTier }],
            ["read", { "*": "allow", "*.env*": "deny" }],
            ["glob", "allow"],
            ["grep", "allow"],
            ["webfetch", "allow"],
            ["websearch", "allow"],
            ["skill", "allow"],
            ["edit", "deny"],
            ["shell", "deny"],
            ["external_directory", "deny"],
            ["doom_loop", "deny"],
            ["question", "deny"],
            ["subagent", "deny"],
            ...AUTOMATION_SELF_MODIFYING_TOOLS.map((tool): [string, "deny"] => [tool, "deny"]),
          ]),
        },
      }
    }

    //   2b. REQ-028:交互只读 agent(composer「只读」档的真载体)。与 codepuppy-automation 的差异:
    //       交互场景有人在场 → question 允许;写/执行仍静态 deny —— 「真被 deny」而非 UI 文案。
    //       委派**会**破只读:子会话只继承父**会话**的 deny(上游 agent/subagent-permissions.ts),
    //       不继承本 agent 的规则,`general` 子任务照样能改文件、跑命令(REQ-236 方案 §1.3 F1)。
    //       所以 `task` 只放行同档自身(如以只读档运行的 `/review`),委派给其它助手一律 deny;
    //       点名助手 / 命令换助手 / 直接子任务三条入口在引擎 session/prompt.ts 按同一条规则问或拒。
    //       第三方 MCP 与插件工具每次询问(方案 §2.0 D1):身份轴闸用本规则集求值,设置里启用了也问。
    //       逃生:CODEPUPPY_READONLY_DISABLE。治理保护名单同 codepuppy-automation(X2,codepuppy-governance.ts)。
    if (!switches.readonlyDisabled) {
      config.agents = {
        ...config.agents,
        [READONLY_AGENT]: {
          description: CODEPUPPY_AGENT_TEXT[READONLY_AGENT].description,
          // REQ-055:对选择器隐藏;CodePuppyComposer 只读档改为提交时 agent 参数,不再依赖可见列表轮转
          hidden: true,
          mode: "primary",
          system: CODEPUPPY_AGENT_TEXT[READONLY_AGENT].prompt,
          permissions: rules([
            ["read", "allow"],
            ["glob", "allow"],
            ["grep", "allow"],
            ["webfetch", "allow"],
            ["websearch", "allow"],
            ["skill", "allow"],
            ["edit", "deny"],
            ["shell", "deny"],
            ["external_directory", "deny"],
            ["subagent", { "*": "deny", [READONLY_AGENT]: "allow" }],
            ["mcp:*", "ask"],
            ["plugin:*", "ask"],
            // BR-01 / BR-10(SPEC-plugin-helper-and-hub v5):助手的只读查找与状态工具不问;安装仍每档都问(hubInstallAsk)。
            // #1897(AC-09):`codepuppy_access` 与免费的云状态查询同一张名单;付费云工具仍每次询问。
            ...readOnlyAllow,
            // 同一条免审批也写在档位伪动作上(只点这几只的名):上一版留下的「始终允许」记录换绑之后不会让它们回到询问(catalog.ts)。
            ["tool-policy-default", readOnlyTier],
          ]),
        },
      }
    }

    //   2d. `#1413`:交互「请求审批」agent(composer 权限档「请求审批」的真载体)。
    //       此前该档提交时**不带 agent**,落到引擎默认 agent `build`,而 build 的规则集基底是 `"*": "allow"` ——
    //       真 `Permission.ask` 实测 edit/bash 直接放行不弹框,「逐次询问」这个副标题是假的
    //       (docs/architecture/2026-09-23-runtime-permission-tiers.md §3)。
    //       语义 = build + edit/bash/task(派给其它助手)改成 ask,**别的一格都不动**:引擎对 config agent 的合成是
    //       `merge(defaults, user) + fromConfig(这里的 permission)`(agent/agent.ts config-agent 分支),
    //       而 build = `merge(defaults, {question: allow, plan_enter: allow}, user)`;所以这里要把 build 对 defaults
    //       的两条覆盖原样带上,否则「请求审批」会比「全部批准」少掉 question 工具。
    //       REQ-236(方案 §2.3):委派给其它助手(模型派子任务 / 点名 / 命令换助手 / 直接子任务)派出前
    //       也问一次 —— 子会话不继承本 agent 的 ask,不问就等于整段跳过「逐次询问」;同档自身不问。
    //       doom_loop 沿用原 ask；交互 read 的密钥文件安全视图由扩展在原授权前提供(#1758)。
    //       `external_directory`(R2:工作区外先问)不写在这里:写进配置会排在用户自己的规则之后、压过它们;由 ext 的 agent 变换
    //       插在引擎底座之后(packages/ext/src/external-directory-rule.ts,`#1662` parity)。
    //       没有 prompt(见 codepuppy-agents.ts 抬头:给了 prompt 就会顶掉整份底座)。
    //       不设逃生 env:composer 选了这档就发 `agent: "codepuppy-ask"`,agent 缺席 = 引擎具名报错(fail-closed),
    //       不是静默回到全放行。治理保护名单同 codepuppy-readonly(CODEPUPPY_INJECTED_AGENTS)。
    //       常驻闸:packages/opencode/test/permission/codepuppy-composer-tiers.test.ts(真 Agent + 真 Permission.ask)。
    config.agents = {
      ...config.agents,
      [UNSANDBOXED_AGENT]: {
        description: CODEPUPPY_AGENT_TEXT[UNSANDBOXED_AGENT].description,
        hidden: true,
        mode: "primary",
        permissions: rules([
          ["tool-policy-default", { "*": "allow", ...readOnlyTier }],
          ["external_directory", "allow"],
          ["read", "allow"],
          ["question", "allow"],
          ["plan_enter", "allow"],
          ["websearch", "allow"],
          ["doom_loop", "ask"],
          ...readOnlyAllow,
        ]),
      },
      [ASK_AGENT]: {
        description: CODEPUPPY_AGENT_TEXT[ASK_AGENT].description,
        hidden: true,
        mode: "primary",
        permissions: rules([
          // BR-01 / BR-10(SPEC-plugin-helper-and-hub v5):助手的只读查找与状态工具不问;安装仍每档都问(hubInstallAsk)。
          ["tool-policy-default", { "*": "ask", ...readOnlyTier }],
          ["question", "allow"],
          ["plan_enter", "allow"],
          // 与另外三个 alpha agent 同形:显式写 websearch allow(defaults 的 `*` 本来就 allow,求值结果不变),
          // 让 #223 的主权闸(applyWebSearchDenies 按 agent 钉 deny / keyless 下逐 agent 核 allow)对它一视同仁。
          ["websearch", "allow"],
          ["edit", "ask"],
          ["shell", "ask"],
          ["subagent", { "*": "ask", [ASK_AGENT]: "allow" }],
          ["doom_loop", "ask"],
        ]),
      },
    }

    //   2c. REQ-024(自动化 A2):standard 可写档 agent。无人值守语义同 codepuppy-automation
    //       (question/task/doom_loop deny,零 ask 硬前提);差异 = edit allow + bash 受限 allow
    //       (破坏类命令模式 deny —— 模式黑名单**非穷尽**,不谎称安全)。定时任务一律用这个档(owner 2026-12-09)。
    if (!switches.automationDisabled) {
      config.agents = {
        ...config.agents,
        [AUTOMATION_DEFAULTS.agentStandard]: {
          description: CODEPUPPY_AGENT_TEXT[AUTOMATION_DEFAULTS.agentStandard].description,
          // REQ-055:对选择器隐藏(同 codepuppy-automation)
          hidden: true,
          mode: "primary",
          system: CODEPUPPY_AGENT_TEXT[AUTOMATION_DEFAULTS.agentStandard].prompt,
          permissions: rules([
            ["tool-policy-default", { "*": "ask", ...readOnlyTier }],
            ["read", { "*": "allow", "*.env*": "deny" }],
            ["glob", "allow"],
            ["grep", "allow"],
            ["webfetch", "allow"],
            ["websearch", "allow"],
            ["skill", "allow"],
            ["edit", "allow"],
            [
              "shell",
              {
                "*": "allow",
                // 破坏类直呼(codex 审计加固:绝对路径/包装器/嵌套 shell/find -delete/git clean 常见绕法补拦;
                // 黑名单仍非穷尽 —— agent prompt 如实声明,根治=沙箱化(后续)):
                "rm *": "deny",
                "*/rm *": "deny",
                "command *": "deny",
                "exec *": "deny",
                "env *": "deny",
                "xargs *": "deny",
                "sh *": "deny",
                "bash *": "deny",
                "zsh *": "deny",
                "eval *": "deny",
                "find * -delete*": "deny",
                "find * -exec *": "deny",
                "git clean*": "deny",
                "git reset --hard*": "deny",
                "sudo *": "deny",
                "chmod *": "deny",
                "chown *": "deny",
                "dd *": "deny",
                "mkfs*": "deny",
                "shutdown*": "deny",
                "reboot*": "deny",
                "kill *": "deny",
                "killall *": "deny",
                "git push*": "deny",
                "npm publish*": "deny",
                "curl * | *": "deny",
                "wget * | *": "deny",
              },
            ],
            ["external_directory", "deny"],
            ["doom_loop", "deny"],
            ["question", "deny"],
            ["subagent", "deny"],
            ...AUTOMATION_SELF_MODIFYING_TOOLS.map((tool): [string, "deny"] => [tool, "deny"]),
          ]),
        },
      }
    }

    // `#1889`: the video connector is no longer injected here; it ships in the preinstalled package:video.

    // kill-switch 下从模型工具表里滤掉 `cloud_web_search` 与本地 `websearch`(可用性;最终闸在 ext)。
    // #223:env 层的 keyless force-off 压不住 `OPENCODE_EXPERIMENTAL` umbrella(见 cloud-web-search.ts)。必须排在 agent 注入之后。
    applyWebSearchDenies(config, { killSwitch })

    // 包 MCP 名在 fork 时内联中和(热层同样只写中和形态,§4.5);连接只由托管收敛开关。包 agent 启停只由热层表达,不在这里冻结(R10)。
    for (const pkg of readRuntimeSnapshot(codepuppyGlobalRoot())?.packages ?? []) for (const item of pkg.entries) {
      if (!item.hostName || item.entry.kind !== "mcp") continue
      injectedMcpNames.add(item.hostName)
      config.mcp = { ...config.mcp, servers: { ...config.mcp?.servers, [item.hostName]: { ...NEUTRALIZED_MCP_SERVER } } }
    }

    // #535 / REQ-109 T6(基线 §② G1、§③):账本禁用覆盖落定后,枚举真实用户全局
    // XDG config 的三个文件。非治理 MCP 以末序 enabled:false 压住;治理 MCP 不复制、不改写。
    // 逐文件失败只 loud 跳过,不得破坏上方任何注入。
    injectMcpDefaultDeny(config, {
      codepuppyConfigPath: codepuppyJsoncPath(),
      userConfigDir: bootstrap.paths.engineConfigDirectory,
      injectedMcpNames,
    })

    // 显式槽与模型底表:main 在 fork 前写好的那两个文件(engine-explicit-config.ts);这里只推出路径,底表以文件在缺为准。
    const modelsFile = engineModelsPath(userDataPath)
    return {
      ok: true,
      config: { content: JSON.stringify(config), ...(file ? { file } : {}) },
      models: fs.existsSync(modelsFile) ? { file: modelsFile } : {},
    }
  } catch (error) {
    // #613:catch 保留(sidecar 照常起,候选形态③),但失败必须离开本进程:
    // warn 是 #607 反向闸门锁住的进程内出声,返回值是送往 main/renderer 的结构化事实。
    console.warn("failed to inject alpha config", error)
    // 失败的配置里没有注入的供应商与策略:放行集合跟着撤掉,ext 与它同口径(provider-allow.ts:没发布 = 本代没治理)。
    publishProviderAllowList(undefined)
    return {
      ok: false,
      error: error instanceof Error ? { message: error.message, stack: error.stack } : { message: String(error) },
      // 注入失败也不让治理底线跟着丢:ext 目录、外部技能移除指令、五个实验开关照样写进去(governanceFloor)。
      // 没有 ext 的话 sidecar 的 I4 判定会拒绝 ready,而不是带着一个没有执行闸的引擎上线。
      config: {
        content: JSON.stringify({
          $schema: "https://opencode.ai/config.json",
          ...governanceFloor(extPluginPath, bootstrap.switches.ecosystemInherit),
        }),
        ...(file ? { file } : {}),
      },
      models: {},
    }
  }
}
