import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { writeEngineConfigForFork } from "./engine-explicit-config"
import { credentialLayout, readCredentialTable } from "../../../ext/host/main/codepuppy-secret-files"
// `#1414` 基线 §三 **S4** 的四格闸门(子票 `#1431` / CODE-2 的退出条件)。
//
// 守的是一件事:**开场白里说的「你能搜网」,必须与模型这一轮手里真有的工具对得上。**
// 勘破(`docs/architecture/2026-09-23-web-tools-account-routing-recon.md` §6 第 6 行)测出
// 全仓有**四处**在判「能不能搜网」,其中 `buildCodePuppyCapabilities` 把结论**直接写进系统提示**,
// 而它与真闸不同源 —— 于是可以「提示说有、工具表里其实没有」,模型要么去调一个不存在的工具,
// 要么凭印象编一个答案。CODE-2 的修法是让提示**消费真闸的判决**而不是自己再判一遍;
// 本文件是那条保证的执行者。
//
// 判官看的是**生产自己写出来的两样东西**,不是两份都由本文件算的期望值:
//   · 「提示里那一行」= 真 `injectCodePuppyConfig` 写到盘上的 `codepuppy-identity.md` 正文里,
//     有没有生产 `buildCodePuppyIdentity` 的 web search 那一行(行本身也从生产取,不抄措辞);
//   · 「工具表的在场性」= 同一次注入交给引擎的配置(`#1662` 起是结果里的 `config.content`,sidecar 放进
//     `start()` 的选项)里的 `permissions` 规则表(顶层与各 agent;2.x `Permission.evaluate` 取 findLast,
//     末条 deny 即把工具从模型工具表里摘掉)与 `mcp.servers.<云>` 在不在、有没有 `disabled:true`。
// 两边来自**不同的代码路径**,所以「它们相等」不是自指等价链。
// 真引擎上的工具表本身(真 fork env → 模型第一次请求)由 engine-cases.test.ts 判;本文件判的是提示那一行与它相符。
//
// 四格 = 登出/BYOK · 登录有额度 · 登录无额度 · kill-switch。
// **「有额度 / 无额度」在桌面侧是同一组输入**,这不是取巧:基线 §二选定的形状就是
// 「额度只在调用那一刻由 account 的 preauth 回答」,桌面不持有额度判据(否决 A:那会造出
// 第二个权威,而且必然过期)。所以第三格断言的是**桌面对额度结构性失明** —— 往环境里塞额度
// 信号,注入产物必须逐字不变。诚实边界:这一条只拦「把额度信号塞进 env 就能改变注入」这一形态;
// 真正的无额度现场(402 的 wire body)归 VERIFY-1,勘破 §9 第 5 条记着那一格还没有真账户。
//
// keyless flag(`OPENCODE_ENABLE_EXA`)不写死成某一格的常量,而是**当成自由变量跑两遍** ——
// 它的值由 main 的 `applyWebSearchSovereignty` 落定,而那一处正是 `#1411`/CODE-1 要改的地方。
// 把它量化掉,本闸门对 CODE-1 前后两种 base 都成立,也就不会变成一条「迎合当下」的期望值。
// `#1662`(OpenCode 2):这个变量 2.x 无读者(`#1667` 清点表 E2)—— 本地 `websearch` 在不在场只看 deny。两遍照跑,
// 期望在两个取值上相同:提示若还读它,keyless=0 那一遍当场红(「工具在而提示没说」)。
//
// **与 CODE-1(`#1411` / PR `#1442`,已合)的分工**:代付态下本地 `websearch` 到底在不在工具表里
// 由它决定,它自己也有一条从真 fork env 一路跑到真 `Permission.disabled` 的闸。本文件因此**不重跑
// 那条链**,只钉住它在**注入面**留下的事实(代付态一个 local deny 都不产生 ⇒ 本地腿随 keyless 在场),
// 并要求提示那一行跟着它走。本文件的 parity 断言对 CODE-1 **前后两种 base 都成立** ——
// 提示那一边是**读**真闸的判决算出来的,不是手抄它的条件。
//
// **与 ADR-046 措辞的差(诚实登记)**:ADR-046 的不变量写的是「**本地** web search 此刻在不在
// 模型工具表里」与提示那一行逐一相符。本文件判的是「提示那一行」⟺「**那一行指得到的**工具里
// 至少有一个在场」(两条腿都对每个 provider 可见,所以那句 "not just the default provider" 对
// 云腿同样成立)。`#1411` 之后,两种读法在**生产会走到的每一格**里都重合 —— main 的
// `applyWebSearchSovereignty` 在非 kill-switch 分支把 `OPENCODE_ENABLE_EXA` 设成 `"1"`,
// 所以本地腿恒在场。唯一还能分叉的是「代付 + 用户自己 export 了 `OPENCODE_ENABLE_EXA=0`」
// 这一臂(本文件的 keyless=0 自由变量正是它):那时 `cloud_cloud_web_search` 在工具表里而本地腿不在。
// **不按字面收窄成「只看本地腿」的理由**:那一臂会**少报** —— 云工具明明在模型手里而提示不说,
// 等于把同一个缺陷翻到另一面;而且它会让 `+websearch+cloudDispatch` 这个 identity 形状在
// keyless=0 时不可达,打红 config 咽喉那条「形状集合 == 登记簿变体集合」的双向锁。
//
// **`#1897`(ADR-055,ADR-005 第 0、1 层,AC-09)**:桌面云 MCP 退役后,云能力是 ext 自己注册的 10 个原生 `cloud_*`。
// 本文件因此多守两件事,都只读生产写出来的东西:
//   · **A1 工具对齐**:名单取 ext 真注册的工具表(真 `CodePuppyExt.setup` 之后驱动它的 `tool.transform`,
//     即 `createCodePuppyTools` + `createHubTools` + `createCloudTools` + 识图 / 视频两件),与 `TOOL_TEXT` 的键逐一对应;
//     名单若取 `TOOL_TEXT` 的键,一个写了说明却没注册的工具看不出来。撤掉 plugin.ts 的原生注册即红。
//     身份文件里「云工具就绪」那一行列出的名单 == 工具表里在场的原生云工具减去本轮被拒的(kill-switch 下的 `cloud_web_search`)。
//   · **A2 文字与权限键**:生产写出的身份文件、`TOOL_TEXT`、注入的 2.x 规则(顶层与各 agent)、随包种子里每份第一方
//     `SKILL.md` 都不得出现 `RETIRED_MODEL_IDENTIFIERS`(云 MCP 时代的模型可见名)与 `RETIRED_PERMISSION_KEYS`(作为规则动作或技能里的键);
//     且这四层(身份文件 / `TOOL_TEXT` / 技能正文 / 回流句)点名的每个 `cloud_*` / `codepuppy_*` 都必须在 A1 那张真工具表里。
// 云那一行看的是主进程的云能力就绪态(`cloudAccessState()`),与平台 / 自带密钥无关;本文件按 main 的调用把它作为 fork 前的输入传入。

import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { CLOUD_NATIVE_TOOLS, RETIRED_MODEL_IDENTIFIERS, RETIRED_PERMISSION_KEYS } from "@opencode/schema/codepuppy-cloud-tools"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import CodePuppyExt from "../../../ext/src/plugin"
import { CLOUD_RUN_RETURN_TEMPLATE, CONTEXT_INJECTIONS, TOOL_TEXT } from "../../../ext/src/context-injection"
import { Effect } from "effect"
import { OpenCodeTools } from "@opencode/core/tool/plugin/opencode"
import { McpResourceTools } from "@opencode/core/tool/plugin/mcp-resource"
import { Environment } from "@opencode/core/environment/index"
import { FileAccess } from "@opencode/core/file-access"
import { Permission } from "@opencode/core/permission"
import { Mcp } from "@opencode/core/mcp/index"
import { Skill } from "@opencode/core/skill"
import { definition } from "@opencode/core/tool/runtime"
import { buildCodePuppyIdentity } from "../../../ext/host/main/codepuppy-identity"
import { injectCodePuppyConfig } from "../../../ext/host/main/codepuppy-config-injection"
import { secretFilePath } from "../../../ext/host/main/codepuppy-secret-files"
import { CLOUD_WEB_SEARCH_TOOL_ID, LOCAL_WEB_SEARCH_TOOL_ID } from "../../../ext/host/main/cloud-web-search"
import { readPreinstallSeed, seedPackageFiles } from "./first-party-seed"
import { publishMainBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { writeComputerUseRuntimeSnapshot } from "./fixtures/cua-mcp/runtime"
import { runtimeSnapshotPath } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { OFFICE_MCP_TOOLS_FIXTURE } from "../../../ext/scripts/gen-office-mcp-tools"
import { COMPUTER_USE_DECLARATION_ID, COMPUTER_USE_DISABLED_NOTE, COMPUTER_USE_INTERRUPTED_NOTE, COMPUTER_USE_MCP_NAME, COMPUTER_USE_PACKAGE_ID, COMPUTER_USE_PERMISSION_NOTES, COMPUTER_USE_SERVER_INSTRUCTIONS, COMPUTER_USE_UNREACHABLE_NOTE } from "../../../ext/host/shared/computer-use-service"
import { handOverCredentials } from "../../test-component/credential-table"

type CloudAccess = "ready" | "recovering" | "logged-out"

// 注入读到的 env 输入 + 它自己写出的 env 输出:逐个快照/清空/还原(与同目录两个注入测试同一份清单)。
// `CODEPUPPY_CLOUD_MCP_URL` 留在清单里:登录态夹具照旧种上它(旧版本登录留下的值),用来证明它不再让云 MCP 回来。
const MANAGED = [
  "CODEPUPPY_JSONC_TRUTH_DISABLE",
  "CODEPUPPY_LEGACY_INSTALL_ROOT",
  "CODEPUPPY_GLOBAL_DIR",
  "CODEPUPPY_OPENCODE_HOME",
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "OPENCODE_CONFIG",
  "OPENCODE_CONFIG_CONTENT",
  "OPENCODE_CONFIG_DIR",
  "OPENCODE_MODELS_PATH",
  "CODEPUPPY_IDENTITY_DISABLE",
  "CODEPUPPY_BEHAVIOR_DISABLE",
  "CODEPUPPY_MODELS_DISABLE",
  "CODEPUPPY_AUTOMATION_DISABLE",
  "CODEPUPPY_READONLY_DISABLE",
  "CODEPUPPY_WEBSEARCH_DISABLE",
  "CODEPUPPY_CLOUD_MCP_URL",
  "CODEPUPPY_BASE_URL",
  "CODEPUPPY_DEFAULT_MODEL",
  "OPENCODE_ENABLE_EXA",
  "OPENCODE_EXPERIMENTAL",
] as const

const saved: Record<string, string | undefined> = {}
let tmp = ""
let userData = ""

beforeEach(() => {
  for (const k of MANAGED) {
    saved[k] = process.env[k]
    delete process.env[k]
  }
  tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-ws-parity-")))
  process.env.CODEPUPPY_GLOBAL_DIR = path.join(tmp, "codepuppy-state", "env", "dev")
  process.env.XDG_CONFIG_HOME = path.join(tmp, "xdg")
  process.env.CODEPUPPY_OPENCODE_HOME = path.join(tmp, "opencode-home")
  process.env.XDG_DATA_HOME = path.join(tmp, "xdg-data")
  for (const d of [process.env.CODEPUPPY_GLOBAL_DIR, process.env.XDG_CONFIG_HOME, process.env.CODEPUPPY_OPENCODE_HOME, process.env.XDG_DATA_HOME])
    fs.mkdirSync(d!, { recursive: true })
  userData = path.join(tmp, "userdata")
  fs.mkdirSync(userData, { recursive: true })
})

afterEach(() => {
  unpublishTestBootstrap()
  for (const k of MANAGED) {
    if (saved[k] === undefined) delete process.env[k]
    else process.env[k] = saved[k]
  }
  if (tmp) fs.rmSync(tmp, { recursive: true, force: true })
})

/** 按 main 的 syncSecretFiles 姿势把密钥种进 {file:} 通道(A6:env 里从不出现密钥值)。 */
const plantSecret = (varName: string, value: string) => {
  const file = secretFilePath(userData, varName)
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, value, { mode: 0o600 })
}

// 提示里的能力行**从生产取**,不抄措辞:用「打开某个能力前后的差集」把行本身解出来。
// 抄一份字面量 = 第二份真源,改了文案这道闸会静默失明。
const capLines = (text: string) => text.split("\n").filter((l) => l.trim().startsWith("- "))
const BASE_LINES = capLines(buildCodePuppyIdentity({}))
const addedTo = (text: string, base: readonly string[]) => capLines(text).filter((l) => !base.includes(l))
const WEBSEARCH_LINE = addedTo(buildCodePuppyIdentity({ websearch: true }), BASE_LINES)[0]!
/** 云能力就绪时那一行:列出调用方给的名单(名单就是它的入参,所以按名单取)。 */
const cloudReadyLine = (tools: readonly string[]) => addedTo(buildCodePuppyIdentity({ cloudReady: true }, tools), BASE_LINES)[0]!
/** 未就绪时那一行:基底里有、一旦就绪就消失的那一行。 */
const CLOUD_NOT_READY_LINE = BASE_LINES.filter((l) => !capLines(buildCodePuppyIdentity({ cloudReady: true }, ["cloud_status"])).includes(l))[0]!

type Cfg = Record<string, any>

type Rule = { action: string; resource: string; effect: string }
type Injected = ReturnType<typeof injectCodePuppyConfig>

/**
 * 注入一次;产物是结果里的 `config.content`(`#1667` 起不再写进环境变量)。`#1698` G2:平台地址与 kill-switch 由 main 的
 * 构建器从它的环境(这里就是 process.env)写进启动文档,sidecar 在注入前发布 —— 每次注入前照此发布一份。
 * `access` 是 main 在 fork 前传给 `writeEngineConfigForFork` 的云能力就绪态(server.ts 的 `cloudAccessState()`)。
 */
const inject = (access: CloudAccess): Injected =>
  silently(() => {
    publishMainBootstrap({ userData })
    writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: userData }).tables), normalizeEngineConfigDocument, access)
    handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1)
    return injectCodePuppyConfig(userData, undefined, "stable", codepuppyBootstrap().paths.userConfig ?? null)
  })

/**
 * ext 真注册的工具表:真 `CodePuppyExt.setup`,再用一个按 2.x 工具编辑器契约记账的编辑器驱动它登记的 `tool.transform`
 * (plugin.ts 的 P8:`createCodePuppyTools` + `createHubTools` + `createCloudTools` + 识图 + 视频理解)。返回名字 → 交给模型的说明。
 * 记账的 Context 与 ext 的 `plugin-host.harness.ts` 的 `recordingContext` 同形(那份带上游测试目录,不进 ui-mac)。
 */
type SeedTool = { readonly name: string; readonly description: string; readonly options?: { readonly namespace?: string } }

/**
 * #1994 §4.1.4:hosted 引擎里 ext 的工具表之外,还有引擎自己的管理 / 资源工具 —— 由上游插件的生产注册代码交来(`opencode.tools`、
 * `opencode.tools.mcp-resources`;它们的服务只在执行时用,注册时给空桩;只有执行环境要说明是本机 —— 移动会话与 worktree 工具只在本机登记)。返回加进来的工具与它们登记的 namespace 说明。
 */
async function upstreamManagementTools(): Promise<{ tools: SeedTool[]; namespaces: Map<string, string> }> {
  const tools: SeedTool[] = []
  const namespaces = new Map<string, string>()
  const draft = { namespace: (ns: { name: string; description: string }) => void namespaces.set(ns.name, ns.description), add: (tool: SeedTool) => void tools.push(tool) }
  const ctx = { tool: { transform: (fn: (editor: never) => void) => Effect.sync(() => (fn(draft as never), { dispose: Effect.void })) }, session: { hook: () => Effect.void } }
  for (const plugin of [OpenCodeTools.Plugin, McpResourceTools.Plugin])
    await Effect.runPromise(
      (plugin.effect(ctx as never) as Effect.Effect<void, never, never>).pipe(
        Effect.provideService(Environment.Service, { local: true } as never),
        Effect.provideService(FileAccess.Service, {} as never),
        Effect.provideService(Permission.Service, {} as never),
        Effect.provideService(Mcp.Service, {} as never),
        Effect.provideService(Skill.Service, {} as never),
      ) as Effect.Effect<void>,
    )
  return { tools, namespaces }
}

const effectiveId = (tool: SeedTool) => (tool.options?.namespace ? `${tool.options.namespace.replaceAll(".", "_")}_${tool.name}` : tool.name)

async function registeredTools(directory: string, seed?: { tools: SeedTool[]; namespaces: Map<string, string> }): Promise<Map<string, string>> {
  return (await registeredToolTable(directory, seed)).descriptions
}

/** 工具表全貌:名字 → 交给模型的说明;名字 → 交给模型的定义(说明 + 入参 schema);namespace → 说明。 */
async function registeredToolTable(directory: string, seed?: { tools: SeedTool[]; namespaces: Map<string, string> }) {
  const transforms: Record<string, Array<(editor: never) => void>> = {}
  const domain = (name: string) =>
    new Proxy(
      {},
      {
        get: (_target, method: string) => {
          if (name === "event" && method === "subscribe")
            return () => ({
              [Symbol.asyncIterator]: () => ({ next: () => new Promise(() => {}), return: async () => ({ done: true, value: undefined }) }),
            })
          return async (...args: unknown[]) => {
            if (method === "transform") (transforms[name] ??= []).push(args[0] as never)
            if (method === "list") return name === "tool" ? [] : name === "session" ? { data: [], cursor: {} } : { data: [] }
            return { dispose: async () => {} }
          }
        },
      },
    )
  const context = new Proxy(
    { location: { directory, project: { id: "global", directory, canonical: directory } } },
    { get: (target, key: string) => (key in target ? (target as Record<string, unknown>)[key] : domain(key)) },
  )
  await silentlyAsync(() => CodePuppyExt.setup(context as never))
  const tools = new Map<string, SeedTool & { id: string }>()
  for (const tool of seed?.tools ?? []) tools.set(effectiveId(tool), { ...tool, id: effectiveId(tool) })
  const namespaces = new Map(seed?.namespaces ?? [])
  for (const transform of transforms.tool ?? [])
    transform({
      add: (tool: SeedTool) => void tools.set(effectiveId(tool), { ...tool, id: effectiveId(tool) }),
      list: () => [...tools.values()],
      get: (id: string) => tools.get(id),
      update: (id: string, fn: (entry: SeedTool & { id: string }) => void) => {
        const entry = tools.get(id)
        if (entry) fn(entry)
      },
      remove: (id: string) => void tools.delete(id),
      namespace: (ns: { name: string; description: string }) => void namespaces.set(ns.name, ns.description),
    } as never)
  // An upstream namespace no tool lives in any more is not in the table (the engine drops empty namespaces from Code Mode).
  for (const name of namespaces.keys()) if (![...tools.values()].some((tool) => tool.options?.namespace === name)) namespaces.delete(name)
  return {
    descriptions: new Map([...tools].map(([name, tool]) => [name, tool.description])),
    definitions: new Map([...tools].map(([name, tool]) => [name, JSON.stringify(definition(tool as never))])),
    namespaces,
  }
}

/** 一次真注入之后,生产写出来的几样东西。 */
function observe(result: Injected, access: CloudAccess) {
  const config: Cfg = JSON.parse(result.config.content)
  const identityFile = (config.instructions as string[]).find((f) => f.endsWith("codepuppy-identity.md"))!
  const identity = fs.readFileSync(identityFile, "utf8")

  // 一个工具在不在模型工具表里:2.x 的 `Permission.evaluate` 在一张规则表里取 findLast(动作名精确或 `*`),
  // 末条是 deny 就摘掉;agent 级规则排在全局之后,所以任一层的判决是 deny 都等于「模型看不到」。
  const deniedIn = (rules: Rule[] | undefined, toolId: string) =>
    rules?.findLast((rule) => rule.action === toolId || rule.action === "*")?.effect === "deny"
  const agents = Object.values((config.agents as Record<string, Cfg | undefined> | undefined) ?? {})
  const denied = (toolId: string) => {
    const top = deniedIn(config.permissions as Rule[] | undefined, toolId)
    const anyAgent = agents.some((a) => deniedIn(a?.permissions as Rule[] | undefined, toolId))
    return { top, anyAgent, either: top || anyAgent }
  }
  const localDeny = denied(LOCAL_WEB_SEARCH_TOOL_ID)
  const cloudDeny = denied(CLOUD_WEB_SEARCH_TOOL_ID)
  // 原生云工具恒注册(A1 钉住);这一轮在场 = 没被规则摘掉。云调用要成,还要主进程的就绪态。
  const cloudToolsPresent = CLOUD_NATIVE_TOOLS.filter((name) => !denied(name).either)
  const rules = [...((config.permissions as Rule[] | undefined) ?? []), ...agents.flatMap((a) => (a?.permissions as Rule[] | undefined) ?? [])]

  return {
    config,
    identity,
    rules,
    promptClaimsWebSearch: identity.includes(WEBSEARCH_LINE),
    promptListsCloudTools: (tools: readonly string[]) => identity.includes(cloudReadyLine(tools)),
    promptSaysCloudNotReady: identity.includes(CLOUD_NOT_READY_LINE),
    // 2.x 的 `websearch` 是内置工具,ext 默认选 exa 供应商(plugin.ts 的 DEFAULT_WEBSEARCH_PROVIDER),不看 keyless flag。
    localWebSearchPresent: !localDeny.either,
    cloudWebSearchPresent: !cloudDeny.either && access === "ready",
    cloudToolsPresent,
    localDeny,
    cloudDeny,
    cloudMcpServer: (config.mcp as Cfg | undefined)?.servers?.codepuppy as Cfg | undefined,
  }
}

const givenLoggedOut = () => {
  // 登出/BYOK:自带密钥,没有平台凭据。
  plantSecret("DEEPSEEK_API_KEY", "sk-byok-parity")
  process.env.CODEPUPPY_BASE_URL = "https://gateway.example.invalid/v1"
  process.env.CODEPUPPY_DEFAULT_MODEL = "deepseek/deepseek-chat"
}
const givenLoggedIn = () => {
  givenLoggedOut()
  plantSecret("CODEPUPPY_API_KEY", "sk-platform-parity")
  // 旧版本登录留下的云 MCP 地址:#1897 起它不再让 `codepuppy` MCP server 回来。
  process.env.CODEPUPPY_CLOUD_MCP_URL = "https://cloud.example/mcp"
}

/** 每格都在 keyless flag 的两个值上各跑一遍 —— 它的值由 CODE-1 正在改的那一处落定,不当常量。 */
const KEYLESS_ARMS = ["1", "0"] as const

const silently = <T,>(run: () => T): T => {
  const error = console.error
  const log = console.log
  console.error = () => {}
  console.log = () => {}
  try {
    return run()
  } finally {
    console.error = error
    console.log = log
  }
}
const silentlyAsync = async <T,>(run: () => Promise<T>): Promise<T> => {
  const error = console.error
  const log = console.log
  console.error = () => {}
  console.log = () => {}
  try {
    return await run()
  } finally {
    console.error = error
    console.log = log
  }
}

describe("S4:系统提示里的「能搜网」与「云工具」与模型工具表的在场性,在各账户态下逐一相符", () => {
  test("先证明判官不瞎:各能力行都解得出来、互不相同、且开关翻面时真的进出正文", () => {
    expect(addedTo(buildCodePuppyIdentity({ websearch: true }), BASE_LINES)).toHaveLength(1)
    expect(WEBSEARCH_LINE).toContain("Web search")
    expect(CLOUD_NOT_READY_LINE).toContain("codepuppy_access")
    expect(cloudReadyLine(["cloud_status"])).not.toBe(CLOUD_NOT_READY_LINE)
    expect(cloudReadyLine(["cloud_status"])).not.toBe(cloudReadyLine(["cloud_status", "cloud_dispatch"]))
    expect(buildCodePuppyIdentity({ websearch: true })).toContain(WEBSEARCH_LINE)
    expect(buildCodePuppyIdentity({ websearch: false })).not.toContain(WEBSEARCH_LINE)
    expect(buildCodePuppyIdentity({ cloudReady: true }, ["cloud_status"])).not.toContain(WEBSEARCH_LINE)
    expect(buildCodePuppyIdentity({ cloudReady: true }, ["cloud_status"])).not.toContain(CLOUD_NOT_READY_LINE)
  })

  for (const keyless of KEYLESS_ARMS) {
    describe(`OPENCODE_ENABLE_EXA=${keyless}`, () => {
      test("① 登出 / BYOK:本地腿在场(2.x 不随 keyless),云工具未就绪;提示与工具表相符", () => {
        givenLoggedOut()
        process.env.OPENCODE_ENABLE_EXA = keyless

        const o = observe(inject("logged-out"), "logged-out")

        // 真闸:登出态一个 deny 都不写(不误伤登出兜底)
        expect(o.localDeny.either).toBe(false)
        expect(o.cloudDeny.either).toBe(false)
        expect(o.cloudMcpServer).toBeUndefined()
        expect(o.cloudWebSearchPresent).toBe(false)
        expect(o.localWebSearchPresent).toBe(true)
        // 相符
        expect(o.promptClaimsWebSearch).toBe(o.localWebSearchPresent || o.cloudWebSearchPresent)
        expect(o.promptClaimsWebSearch).toBe(true)
        expect(o.promptSaysCloudNotReady).toBe(true)
        expect(o.promptListsCloudTools(o.cloudToolsPresent)).toBe(false)
      })

      test("② 登录(有额度):两条搜网腿都在场,提示逐个列出工具表里在场的原生云工具;云 MCP 不回来", () => {
        givenLoggedIn()
        process.env.OPENCODE_ENABLE_EXA = keyless

        const o = observe(inject("ready"), "ready")

        expect(o.cloudMcpServer).toBeUndefined()
        expect(o.cloudDeny.either).toBe(false)
        expect(o.cloudWebSearchPresent).toBe(true)
        // 本地腿:`#1411`(PR `#1442`)之后代付态一个 local deny 都不产生 ⇒ 两条腿同时在模型工具表里 = ADR-046 目标态表格第二行。
        expect(o.localDeny.top).toBe(false)
        expect(o.localDeny.anyAgent).toBe(false)
        expect(o.localWebSearchPresent).toBe(true)
        // 相符
        expect(o.promptClaimsWebSearch).toBe(o.localWebSearchPresent || o.cloudWebSearchPresent)
        expect(o.promptClaimsWebSearch).toBe(true)
        expect(o.cloudToolsPresent).toEqual([...CLOUD_NATIVE_TOOLS])
        expect(o.promptListsCloudTools(o.cloudToolsPresent)).toBe(true)
        expect(o.promptSaysCloudNotReady).toBe(false)
      })

      test("②′ 登录但凭据在续期:工具表不变,提示只说云工具存在、先调 codepuppy_access", () => {
        givenLoggedIn()
        process.env.OPENCODE_ENABLE_EXA = keyless

        const o = observe(inject("recovering"), "recovering")

        expect(o.cloudToolsPresent).toEqual([...CLOUD_NATIVE_TOOLS])
        expect(o.promptSaysCloudNotReady).toBe(true)
        expect(o.promptListsCloudTools(o.cloudToolsPresent)).toBe(false)
        expect(o.promptClaimsWebSearch).toBe(o.localWebSearchPresent || o.cloudWebSearchPresent)
      })

      test("③ 登录(无额度):额度信号进不了桌面 ⇒ 注入产物与有额度态逐字相同,提示不多说也不少说", () => {
        givenLoggedIn()
        process.env.OPENCODE_ENABLE_EXA = keyless
        const withQuota = observe(inject("ready"), "ready")

        // 重跑一次,唯一的差别是环境里多了「这个账户没钱了」的信号。
        process.env.CODEPUPPY_ACCOUNT_BALANCE_FEN = "0"
        process.env.CODEPUPPY_ACCOUNT_PLAN_STATUS = "expired"
        try {
          const noQuota = observe(inject("ready"), "ready")

          // 桌面对额度结构性失明:同一组桌面输入 ⇒ 同一份产物。基线 §二否决 A —— 桌面持有额度判据
          // 会造出第二个权威,而且必然过期(fork 时算、整个会话恒定,充值也不会变)。
          expect(noQuota.identity).toBe(withQuota.identity)
          expect(noQuota.promptClaimsWebSearch).toBe(withQuota.promptClaimsWebSearch)
          expect(noQuota.config.permissions).toEqual(withQuota.config.permissions)
          expect(noQuota.config.agents).toEqual(withQuota.config.agents)
          expect(noQuota.config.mcp).toEqual(withQuota.config.mcp)
          // 而且仍然相符:拒绝发生在调用那一刻(gateway 的 402 → CloudToolFailureV1,next = cloud_account_status),不是在工具表里
          expect(noQuota.cloudWebSearchPresent).toBe(true)
          expect(noQuota.promptClaimsWebSearch).toBe(noQuota.localWebSearchPresent || noQuota.cloudWebSearchPresent)
        } finally {
          delete process.env.CODEPUPPY_ACCOUNT_BALANCE_FEN
          delete process.env.CODEPUPPY_ACCOUNT_PLAN_STATUS
        }
      })

      test("④ kill-switch:两条搜网腿都不在场,「能搜网」那一行消失;云工具名单里没有 cloud_web_search,其余照列", () => {
        givenLoggedIn()
        process.env.OPENCODE_ENABLE_EXA = keyless
        process.env.CODEPUPPY_WEBSEARCH_DISABLE = "1"

        const o = observe(inject("ready"), "ready")

        // kill-switch 半场逐字保留(ADR-046 D3):两个工具 id 都被钉 deny
        expect(o.localDeny.top).toBe(true)
        expect(o.localDeny.anyAgent).toBe(true)
        expect(o.cloudDeny.top).toBe(true)
        expect(o.cloudDeny.anyAgent).toBe(true)
        expect(o.cloudMcpServer).toBeUndefined()
        expect(o.localWebSearchPresent).toBe(false)
        expect(o.cloudWebSearchPresent).toBe(false)
        expect(o.promptClaimsWebSearch).toBe(false)
        expect(o.cloudToolsPresent).toEqual(CLOUD_NATIVE_TOOLS.filter((name) => name !== CLOUD_WEB_SEARCH_TOOL_ID))
        expect(o.promptListsCloudTools(o.cloudToolsPresent)).toBe(true)
        expect(o.promptListsCloudTools(CLOUD_NATIVE_TOOLS)).toBe(false)
      })
    })
  }

  test("先证明这道闸测得出已知的坏:一个只看 keyless flag、丢掉真闸判决的假判据,在四格里必然与工具表对不上", () => {
    // 这正是本票要消灭的形态 —— 提示自己算一遍「能不能搜网」,不问真闸。
    const naive = () => process.env.OPENCODE_ENABLE_EXA !== "0"
    const mismatches: string[] = []

    for (const [label, arrange] of [
      ["登出", givenLoggedOut],
      ["kill-switch", () => (givenLoggedIn(), void (process.env.CODEPUPPY_WEBSEARCH_DISABLE = "1"))],
    ] as const) {
      for (const keyless of KEYLESS_ARMS) {
        // 每一轮换一份干净的 userData 与 config 起点
        userData = fs.mkdtempSync(path.join(tmp, "ud-"))
        delete process.env.CODEPUPPY_CLOUD_MCP_URL
        delete process.env.CODEPUPPY_WEBSEARCH_DISABLE
        arrange()
        process.env.OPENCODE_ENABLE_EXA = keyless

        const access: CloudAccess = label === "登出" ? "logged-out" : "ready"
        const o = observe(inject(access), access)
        const truth = o.localWebSearchPresent || o.cloudWebSearchPresent
        // 生产(已修)必须与真相一致
        expect(o.promptClaimsWebSearch, `${label}/keyless=${keyless}`).toBe(truth)
        // 假判据在哪几格与真相不符 —— 至少要有一格,否则本文件的 parity 断言是空对空
        if (naive() !== truth) mismatches.push(`${label}/keyless=${keyless}`)
      }
    }

    // 2.x 上 keyless flag 无读者:登出 / keyless=0 那格工具其实在,假判据说没有;kill-switch / keyless=1 那格反过来。
    expect(mismatches).toEqual(["登出/keyless=0", "kill-switch/keyless=1"])
  })
})

// ── A1 / A2(`#1897`,AC-09)──────────────────────────────────────────────────────

const IDENTIFIER = (name: string) => new RegExp(`(?<![A-Za-z0-9_])${name}(?![A-Za-z0-9_])`)
/** 模型可见文字里出现的退役名(云 MCP 时代的模型函数名)。 */
const retiredNamesIn = (text: string) => RETIRED_MODEL_IDENTIFIERS.filter((name) => IDENTIFIER(name).test(text))
/** 技能正文里以「键」出现的退役权限键(YAML `bash:` / JSON `"bash":`);正文里的普通英文词不算。 */
const retiredKeysIn = (text: string) =>
  RETIRED_PERMISSION_KEYS.filter((key) => new RegExp(`(^|\\n)\\s*["']?${key}["']?\\s*:`).test(text))
/** 2.x 规则里以动作出现的退役权限键或退役名。 */
const retiredActionsIn = (rules: readonly Rule[]) =>
  rules.map((rule) => rule.action).filter((action) => (RETIRED_PERMISSION_KEYS as readonly string[]).includes(action) || (RETIRED_MODEL_IDENTIFIERS as readonly string[]).includes(action))

/** 模型可见文字里点名的工具(`cloud_*` / `codepuppy_*`,以及随包 MCP 服务带连字符的 `codepuppy-computer-use_*`)。 */
const TOOL_REFERENCE = /(?<![A-Za-z0-9_-])(?:(?:cloud|codepuppy)_|codepuppy-computer-use_)[a-z0-9_]+/g
/**
 * 形同工具名、但逐条核实过不是工具的写法(按上下文去掉,不按名字放行 —— 同一个名字被写成「调用它」仍会被点名):
 *   · `from codepuppy_office import` 与 `codepuppy_office.OfficeExcel` —— Office 技能让脚本导入的 Python 模块与它的类
 *     (office-excel.test.ts 真导入它;WORKFLOW.md 写的是后一种);它不是配置键、不是环境变量,也不是模型可调的工具。
 */
const NOT_TOOL_FORMS: readonly RegExp[] = [/from codepuppy_office import/g, /codepuppy_office\.OfficeExcel\b/g]
/** #2018:同一个随包工具在 Code Mode 里的写法 `tools["codepuppy-computer-use"].<tool>`,归一成 `codepuppy-computer-use_<tool>` 再核对。 */
const CODE_MODE_TOOL_REFERENCE = /tools\["(codepuppy-computer-use)"\]\.([a-z0-9_]+)/g
/** 文字点名了随包桌面操控工具(两种写法之一)。 */
const COMPUTER_USE_REFERENCE = /codepuppy-computer-use_|tools\["codepuppy-computer-use"\]/
const toolReferencesIn = (text: string) => {
  const rest = NOT_TOOL_FORMS.reduce((remaining, form) => remaining.replace(form, ""), text)
  return [...new Set([...[...rest.matchAll(TOOL_REFERENCE)].map((match) => match[0]), ...[...rest.matchAll(CODE_MODE_TOOL_REFERENCE)].map((match) => `${match[1]}_${match[2]}`)])]
}

/**
 * 随包种子里每个第一方包 `skills/` 树下的每份 Markdown(从提交进库的 ZIP 逐字节核验后解出,与安装同一条读法):
 * `SKILL.md` 之外,技能按需读的 `references/*.md`、子技能与模板正文同样会被模型读到。
 */
async function seedSkillTexts(): Promise<Array<[string, string]>> {
  const resources = path.resolve(import.meta.dir, "../../../ext/resources")
  const out: Array<[string, string]> = []
  for (const item of readPreinstallSeed(resources).packages) {
    const files = await seedPackageFiles(resources, item)
    for (const [file, bytes] of files)
      if (file.startsWith("skills/") && file.endsWith(".md")) out.push([`${item.id}:${file}`, new TextDecoder().decode(bytes)])
  }
  return out
}

describe("A1 · 工具对齐:说明与 ext 真注册的工具表逐一对应", () => {
  test("TOOL_TEXT 的每一条都有一个已实例化的工具,每个已实例化的工具都有一条说明;交给模型的说明就是那一条", async () => {
    publishMainBootstrap({ userData })
    const directory = path.join(tmp, "project")
    fs.mkdirSync(directory, { recursive: true })
    const registered = await registeredTools(directory)

    expect([...registered.keys()].sort()).toEqual(Object.keys(TOOL_TEXT).sort())
    for (const name of CLOUD_NATIVE_TOOLS) expect(registered.has(name), `${name} 未注册`).toBe(true)
    for (const [name, description] of registered)
      expect(description, `${name} 交给模型的说明不是 TOOL_TEXT 那一条`).toBe(TOOL_TEXT[name as keyof typeof TOOL_TEXT].description)
  })
})

describe("A2 · 文字与权限键:模型可见文字、2.x 规则与第一方技能正文里没有云 MCP 时代的名字", () => {
  test("先证明判官不瞎:写进 codepuppy_await、bash 键、task 动作就当场点名;相近的合法名不误报", () => {
    expect(retiredNamesIn("call codepuppy_await when done")).toEqual(["codepuppy_await"])
    expect(retiredNamesIn("codepuppy_hub_status, cloud_status, codepuppy_access")).toEqual([])
    expect(retiredKeysIn("---\npermission:\n  bash: allow\n---")).toEqual(["bash"])
    expect(retiredKeysIn("Run it in a bash shell; list the tasks.")).toEqual([])
    expect(retiredActionsIn([{ action: "task", resource: "*", effect: "allow" }])).toEqual(["task"])
  })

  test("身份文件(各账户态)、TOOL_TEXT、回流句、注入的 2.x 规则、种子里每份 SKILL.md 都干净", async () => {
    const found: string[] = []
    for (const [label, arrange, access] of [
      ["登出", givenLoggedOut, "logged-out"],
      ["登录", givenLoggedIn, "ready"],
      ["续期", givenLoggedIn, "recovering"],
      ["kill-switch", () => (givenLoggedIn(), void (process.env.CODEPUPPY_WEBSEARCH_DISABLE = "1")), "ready"],
    ] as const) {
      userData = fs.mkdtempSync(path.join(tmp, "ud-"))
      delete process.env.CODEPUPPY_WEBSEARCH_DISABLE
      arrange()
      const o = observe(inject(access), access)
      for (const name of retiredNamesIn(o.identity)) found.push(`identity/${label}: ${name}`)
      for (const action of retiredActionsIn(o.rules)) found.push(`rules/${label}: ${action}`)
    }
    for (const [tool, text] of Object.entries(TOOL_TEXT)) {
      for (const name of retiredNamesIn(text.description)) found.push(`TOOL_TEXT.${tool}.description: ${name}`)
      for (const [arg, desc] of Object.entries(text.args))
        for (const name of retiredNamesIn(desc)) found.push(`TOOL_TEXT.${tool}.args.${arg}: ${name}`)
    }
    for (const name of retiredNamesIn(CLOUD_RUN_RETURN_TEMPLATE)) found.push(`CLOUD_RUN_RETURN_TEMPLATE: ${name}`)
    const skills = await seedSkillTexts()
    expect(skills.some(([file]) => file.startsWith("package:core-skills:"))).toBe(true)
    for (const [file, text] of skills) {
      for (const name of retiredNamesIn(text)) found.push(`${file}: ${name}`)
      for (const key of retiredKeysIn(text)) found.push(`${file}: key ${key}`)
    }
    expect(found).toEqual([])
  })

  // R1 Major 6:只查退役名拦不住「写了一个从没注册过的工具名」。四层感知里每一个被点名的 `cloud_*` / `codepuppy_*`
  // 都必须是 ext 真实例化的那张工具表里的一个。
  test("先证明判官不瞎:「call cloud_nonexistent」被点名;Python 导入的那一种写法不算,写成「调用它」仍算", () => {
    const registered = new Set(["cloud_status"])
    const unknown = (text: string) => toolReferencesIn(text).filter((name) => !registered.has(name))
    expect(unknown("call cloud_nonexistent, then cloud_status")).toEqual(["cloud_nonexistent"])
    expect(unknown("from codepuppy_office import OfficeExcel")).toEqual([])
    expect(unknown("`codepuppy_office.OfficeExcel` is in site-packages")).toEqual([])
    expect(unknown("call codepuppy_office to recalculate")).toEqual(["codepuppy_office"])
    expect(unknown("CODEPUPPY_CLOUD_MCP_URL and codepuppy-identity.md")).toEqual([])
    // SPEC-computer-use BR-08:连字符的随包 MCP 工具名也被点名(`codepuppy-computer-use_*` 这种通配写法不是工具)。
    expect(unknown("start with codepuppy-computer-use_get_window_state; `codepuppy-computer-use_*` tools")).toEqual(["codepuppy-computer-use_get_window_state"])
    // #2018:Code Mode 写法同样被点名(归一成服务名_工具名);`tools["codepuppy-computer-use"].<tool>(…)` 这种通配写法不是工具。
    expect(unknown('call `tools["codepuppy-computer-use"].<tool>(…)`, then tools["codepuppy-computer-use"].list_windows({})')).toEqual(["codepuppy-computer-use_list_windows"])
    expect(COMPUTER_USE_REFERENCE.test('tools["codepuppy-computer-use"].list_windows')).toBe(true)
  })

  test("四层感知点名的每个工具都已实例化:身份文件(各账户态)、TOOL_TEXT、第一方技能正文、回流句", async () => {
    publishMainBootstrap({ userData })
    const directory = path.join(tmp, "project")
    fs.mkdirSync(directory, { recursive: true })
    // #1994:hosted 工具表 = ext 的工具 + 归到 `codepuppy` 的引擎管理 / 资源工具
    const registered = await registeredTools(directory, await upstreamManagementTools())
    // SPEC-computer-use:随包桌面操控的工具在连上之前就由第一方声明交给模型(core codepuppy-first-party-mcp.ts),名字 = 服务名_工具名。
    const declared = new Map(
      (JSON.parse(fs.readFileSync(OFFICE_MCP_TOOLS_FIXTURE, "utf8")).formats[COMPUTER_USE_DECLARATION_ID].tools as { name: string; description?: string }[]).map(
        (tool) => [tool.name, tool.description ?? ""] as const,
      ),
    )
    for (const [name, description] of declared) registered.set(`${COMPUTER_USE_MCP_NAME}_${name}`, description)
    const tiers: Record<string, Array<[string, string]>> = { identity: [], tool_text: [], skills: [], return: [] }
    for (const [label, arrange, access] of [
      ["登出", givenLoggedOut, "logged-out"],
      ["登录", givenLoggedIn, "ready"],
      ["续期", givenLoggedIn, "recovering"],
      ["kill-switch", () => (givenLoggedIn(), void (process.env.CODEPUPPY_WEBSEARCH_DISABLE = "1")), "ready"],
      ["桌面操控已启用", () => (givenLoggedOut(), publishMainBootstrap({ userData }), writeComputerUseRuntimeSnapshot(runtimeSnapshotPath(codepuppyBootstrap().paths.globalRoot), userData)), "logged-out"],
    ] as const) {
      userData = fs.mkdtempSync(path.join(tmp, "ud-"))
      delete process.env.CODEPUPPY_WEBSEARCH_DISABLE
      arrange()
      tiers.identity!.push([`identity/${label}`, observe(inject(access), access).identity])
    }
    for (const [tool, text] of Object.entries(TOOL_TEXT)) {
      tiers.tool_text!.push([`TOOL_TEXT.${tool}.description`, text.description])
      for (const [arg, desc] of Object.entries(text.args)) tiers.tool_text!.push([`TOOL_TEXT.${tool}.args.${arg}`, desc])
    }
    // 随包桌面操控工具的说明也是第 1 层:第一方声明原样交给模型。
    for (const [name, description] of declared) tiers.tool_text!.push([`${COMPUTER_USE_DECLARATION_ID}.tools.${name}.description`, description])
    // #2018:桥接服务握手交出的 instructions(引擎渲进 <mcp_instructions>),点名的每个入口都要是已声明的工具。
    tiers.tool_text!.push([`${COMPUTER_USE_DECLARATION_ID}.instructions`, COMPUTER_USE_SERVER_INSTRUCTIONS])
    tiers.skills = await seedSkillTexts()
    // `#2010` 切片 B:预装种子里的桌面操控技能正文与它按需读的 references 在第 2 层,点名的是随包桌面操控工具(下面逐个核对已声明)。
    expect(tiers.skills.filter(([file, text]) => file.startsWith(`${COMPUTER_USE_PACKAGE_ID}:`) && COMPUTER_USE_REFERENCE.test(text)).map(([file]) => file).sort())
      .toEqual(["SKILL.md", "references/browser.md", "references/macos.md", "references/windows.md", "references/workflow.md"].map((file) => `${COMPUTER_USE_PACKAGE_ID}:skills/computer-use/${file}`))
    tiers.return!.push(["CLOUD_RUN_RETURN_TEMPLATE", CLOUD_RUN_RETURN_TEMPLATE])
    // ADR-005 第 3 层:桌面操控宿主交回模型的缺权 / 断开 / 包已关的话。
    for (const [item, text] of Object.entries(COMPUTER_USE_PERMISSION_NOTES)) tiers.return!.push([`COMPUTER_USE_PERMISSION_NOTES.${item}`, text])
    tiers.return!.push(["COMPUTER_USE_INTERRUPTED_NOTE", COMPUTER_USE_INTERRUPTED_NOTE], ["COMPUTER_USE_DISABLED_NOTE", COMPUTER_USE_DISABLED_NOTE], ["COMPUTER_USE_UNREACHABLE_NOTE", COMPUTER_USE_UNREACHABLE_NOTE])

    // 包启用那一格的身份文件确实点名了桌面操控工具,其余各格没有(包启停投影)。
    expect(tiers.identity!.filter(([, text]) => COMPUTER_USE_REFERENCE.test(text)).map(([where]) => where)).toEqual(["identity/桌面操控已启用"])
    const unknown: string[] = []
    for (const [tier, texts] of Object.entries(tiers)) {
      const named = texts.flatMap(([, text]) => toolReferencesIn(text))
      expect(named.length, `${tier} 一个工具都没点名 —— 判官读错了文字`).toBeGreaterThan(0)
      for (const [where, text] of texts) for (const name of toolReferencesIn(text)) if (!registered.has(name)) unknown.push(`${where}: ${name}`)
    }
    expect(unknown).toEqual([])
  })
})

// ── #1994 AC-01 · 四层零 `opencode`(DESIGN-desktop-sole-authority-and-ux §4.1.4)─────────────────────────────────────
//
// 模型看得到的 Code Puppy 产品面:Tier 0 身份文件(各账户态)与工具表里的名字 / namespace 说明;Tier 1 每个工具交给模型的定义
// (说明 + 入参 schema,含归口的引擎工具)与 TOOL_TEXT;Tier 2 种子技能正文与注入的 2.x 规则;Tier 3 登记簿里每一句
// 错误 / 拒绝 / 回流文字。上游包模块 specifier(`@opencode/…`)、`.opencode` 路径与 `opencode.json(c)` 文件名是实体引用,不算;
// 定制中心搜索的第三方来源名(hub 说明里的「OpenCode npm」、种子技能 plugin-helper 里的来源次序「Claude → Codex → OpenCode」)
// 是第三方插件生态的名字,不算(它们是 hub 的来源,不是 Code Puppy 自称)。

const ALLOWED_OPENCODE: ReadonlyArray<[RegExp, string]> = [
  [/@opencode\//g, ""],
  [/(^|[\s"'`(~/])\.opencode(?=[/\s"'`)]|$)/g, "$1"],
  [/\bopencode\.jsonc?\b/g, ""],
  [/\bOpenCode npm\b/g, ""],
  [/Claude → Codex → OpenCode/g, ""],
]
const opencodeLeaks = (text: string): string[] => {
  let rest = text
  for (const [pattern, keep] of ALLOWED_OPENCODE) rest = rest.replace(pattern, keep)
  return [...rest.matchAll(/.{0,30}opencode.{0,30}/gi)].map((match) => match[0])
}

async function productSurfaces(seed: { tools: SeedTool[]; namespaces: Map<string, string> }): Promise<Array<[string, string]>> {
  publishMainBootstrap({ userData })
  const directory = path.join(tmp, "project")
  fs.mkdirSync(directory, { recursive: true })
  const table = await registeredToolTable(directory, seed)
  const out: Array<[string, string]> = []
  for (const [label, arrange, access] of [
    ["登出", givenLoggedOut, "logged-out"],
    ["登录", givenLoggedIn, "ready"],
    ["续期", givenLoggedIn, "recovering"],
    ["kill-switch", () => (givenLoggedIn(), void (process.env.CODEPUPPY_WEBSEARCH_DISABLE = "1")), "ready"],
  ] as const) {
    userData = fs.mkdtempSync(path.join(tmp, "ud-"))
    delete process.env.CODEPUPPY_WEBSEARCH_DISABLE
    arrange()
    const o = observe(inject(access), access)
    out.push([`tier0 identity/${label}`, o.identity], [`tier2 rules/${label}`, JSON.stringify(o.rules)])
  }
  for (const name of table.descriptions.keys()) out.push([`tier0 tool name`, name])
  for (const [name, description] of table.namespaces) out.push([`tier0 namespace ${name}`, `${name}: ${description}`])
  for (const [name, text] of table.definitions) out.push([`tier1 definition ${name}`, text])
  for (const [tool, text] of Object.entries(TOOL_TEXT)) out.push([`tier1 TOOL_TEXT.${tool}`, JSON.stringify(text)])
  for (const [file, text] of await seedSkillTexts()) out.push([`tier2 ${file}`, text])
  for (const f of CONTEXT_INJECTIONS) {
    const texts = f.kind === "text" ? [f.text] : f.kind === "template" ? [f.template] : f.kind === "rebrand" ? [f.to] : f.kind === "wrapper" ? [f.head, f.mid, f.tail] : []
    for (const text of texts) out.push([`tier3 ${f.id}`, text])
  }
  return out
}

describe("#1994 AC-01 · 四层零 opencode:身份、工具定义、种子技能与规则、错误与拒绝文案", () => {
  test("先证明判官不瞎:上游 namespace / 工具名 / 自称被点名;包 specifier、.opencode 路径、opencode.json 与「OpenCode npm」不误报", () => {
    expect(opencodeLeaks("call tools.opencode.session_move")).toHaveLength(1)
    expect(opencodeLeaks("opencode_session_rename")).toHaveLength(1)
    expect(opencodeLeaks("Tools for managing OpenCode itself")).toHaveLength(1)
    expect(opencodeLeaks("import { x } from \"@opencode/plugin\"; edit .opencode/agent or ~/.opencode or opencode.jsonc; search OpenCode npm")).toEqual([])
  })

  test("hosted 工具表(ext + 归到 codepuppy 的引擎工具)与四层文字里零 opencode;归口的 8 项都在", async () => {
    const seed = await upstreamManagementTools()
    expect(seed.tools.map(effectiveId).sort()).toEqual(
      ["session_rename", "session_move", "worktree_create", "worktree_list", "worktree_remove", "models", "list_mcp_resources", "read_mcp_resource"].map((name) => `opencode_${name}`).sort(),
    )
    const surfaces = await productSurfaces(seed)
    expect(surfaces.filter(([label]) => label.startsWith("tier0 tool name")).map(([, name]) => name)).toEqual(
      expect.arrayContaining(seed.tools.map((tool) => effectiveId(tool).replace(/^opencode_/, "codepuppy_"))),
    )
    for (const tier of ["tier0", "tier1", "tier2", "tier3"]) expect(surfaces.some(([label]) => label.startsWith(tier)), `${tier} 一条文字都没收到`).toBe(true)
    expect(surfaces.flatMap(([where, text]) => opencodeLeaks(text).map((leak) => `${where}: ${leak}`))).toEqual([])
  })

  test("有毒夹具反向变红:不经 ext 归口的上游工具表,或混进一句上游自称,判官当场点名", async () => {
    const seed = await upstreamManagementTools()
    // 上游原样的工具名与 namespace 说明(ext 的 transform 没跑在它们上面)
    const raw: Array<[string, string]> = [
      ...seed.tools.map((tool) => ["tier0 tool name", effectiveId(tool)] as [string, string]),
      ...[...seed.namespaces].map(([name, description]) => [`tier0 namespace ${name}`, `${name}: ${description}`] as [string, string]),
    ]
    expect(raw.flatMap(([where, text]) => opencodeLeaks(text).map((leak) => `${where}: ${leak}`)).length).toBeGreaterThanOrEqual(seed.tools.length + 1)
    const toxic: Array<[string, string]> = [...(await productSurfaces(seed)), ["tier3 toxic", "This tool is part of OpenCode; retry with tools.opencode.models."]]
    const named = toxic.flatMap(([where, text]) => opencodeLeaks(text).map((leak) => `${where}: ${leak}`))
    expect(named.length).toBeGreaterThan(0)
    expect(named.every((line) => line.startsWith("tier3 toxic: "))).toBe(true)
  })
})
