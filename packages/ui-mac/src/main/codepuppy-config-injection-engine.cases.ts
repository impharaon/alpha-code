import { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } from "../../../ext/host/main/codepuppy-environment"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { packageStoreFixture, seedInstalledPackage } from "../../test-component/package-store-fixture"
import { setPackageState } from "./packages-store/packages"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { standaloneOpenCodeConfigDirectory } from "./engine-paths"
import { normalizeEngineConfigDocument } from "../../test-component/codepuppy-bootstrap-fixture"
import { readCredentialTable, credentialLayout } from "../../../ext/host/main/codepuppy-secret-files"
// `#1667`(#1662 L5,基线 §2.7 / §3 S6,裁决书 N3、R17、OOR-1,编排器 U1):注入产物交给真引擎之后,Code Puppy 握着的决定
// 是否仍由 Code Puppy 决定 —— 每一条都带反向臂:去掉我们的注入或设置,OpenCode 的默认接管,断言随之变红。
//
//   ① 外部技能不继承(S6):临时 HOME 的 `~/.claude/skills/probe`、`~/.agents/skills/probe-global`,临时项目的
//      `.agents/skills/probe-project`,三条都不在 `GET /api/skill` 里;#1994 BR-01 起桌面宿主根本不发现这些目录,
//      CODEPUPPY_ECOSYSTEM_INHERIT=1(不写移除指令)也一样 —— 正常宿主照常发现它们的对照臂在 core 的
//      codepuppy-discovery-sovereignty.test.ts。
//   ② 模型与提供方清单(C7):真引擎的 `GET /api/provider` 里有注入的平台节点与 BYOK 节点;反向臂:去掉注入的
//      `provider.use` 语句 ⇒ OpenCode 自己目录里的 provider 也出现。
//   ③ 引擎的实验开关(§2.7 判据三臂;U1 起 todo 开、其余全关),用引擎自己的 `Flag.resolve` 判:发布渠道 ⇒ 默认全关
//      (local ⇒ 除「只能点名打开」的以外全开);项目 opencode.json 写 `experimental.all_flags: true` ⇒ 仍是我们的值(去掉注入的显式值 ⇒ 全开);
//      启动 shell 里带 `OPENCODE_FLAGS=all` ⇒ 仍是我们的值(把它留在继承给引擎的环境里 ⇒ 全开)。
//   ④ 出厂技能目录(接缝裁决 A):内联文档的 `skills` 列出的目录,启动后新写进去的技能不重启就出现(文件监听开着);
//      反向臂:注入里没有这个目录 ⇒ 不出现。
//   ⑤ 出厂 /init、/review(接缝裁决 C):真引擎跑命令,用户回合正文是 ext 登记的模板(参数由引擎代入),/review 在子会话里跑;
//      反向臂:CODEPUPPY_PROMPT_REBRAND_DISABLE=1 不写 commands ⇒ 引擎自带的那两条。另量一条层序:同名时内联文档压过用户全局配置。
//   ⑧ 项目导入的技能(编排器裁决 2026-11-12):显式文件 `skills` 里那一条相对路径 `./.codepuppy/skills`,2.x 按会话所在的项目目录
//      解析 —— 项目 A 经 ecosystem-import 导入后不重启就可用;没有该目录的项目 B 没有;A 看不到 B 导入的;反向臂(今天的代码,
//      显式文件里没有这一条)⇒ A 导入的技能不可用。不看 consent(与 v1 同:ext 的信任门只管 mcp 与 agent 控制字段)。
//      与 v1 的三处差别(已裁决接受):① 目录在、项目 codepuppy.jsonc 里没写注册,也会加载;② 项目在 skills.paths 里写的其它条目
//      不生效;③ ext 的项目身份检查不适用 —— 软链照跟,会话位置是 HOME 时读 `~/.codepuppy/skills`。
// 引擎跑在临时 HOME/XDG 沙箱里(packages/ext/test-fixtures/engine-sandbox.ts),绝不碰 owner 的数据目录。
//
// 本文件由同名 `.test.ts` 宿主起一个独立的 `bun test` 子进程来跑(仓内 `*.cases.ts` 惯例):沙箱要把 HOME / XDG_* / TMPDIR
// 改指临时目录,而上游在模块装载时就按它们算全局根目录 —— 放在独立进程里,既不会被同进程里先装载的上游模块抢先,
// 也不会把改过的环境留给整包测试里排在后面的文件。
import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { ConfigFlag } from "@opencode/schema/config/flag"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as path from "node:path"
import { assertEngineSandboxed, engineSandbox, engineSlot } from "../../../ext/test-fixtures/engine-sandbox"
import { buildEngineServerOptions, ENGINE_RELEASE_CHANNEL } from "../../../ext/host/main/engine-server-options"
import { withEngineAuthorization } from "../../../ext/host/main/engine-authorization"
import { UPSTREAM_ONLY_PLUGINS, injectCodePuppyConfig } from "../../../ext/host/main/codepuppy-config-injection"

import { watchExplicitSources, writeEngineConfigForFork, writeFactoryConfig } from "./engine-explicit-config"
import { customProviderSecretName, secretFilePath } from "../../../ext/host/main/codepuppy-secret-files"
import { PLATFORM_API_KEY_PLACEHOLDER } from "../../../ext/host/main/codepuppy-models"
import { createSidecarEnv } from "../../../ext/host/main/sidecar-env"
import type { EngineFetch } from "../../../ext/host/main/in-process-engine"
import { CODEPUPPY_INIT_TEMPLATE, CODEPUPPY_REVIEW_TEMPLATE } from "../../../ext/src/codepuppy-prompts"
import { publishMainBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { engineGlobalConfigDirectory } from "./engine-paths"
import { homedir } from "node:os"
import { engineProjectTrust } from "../../../ext/host/main/engine-project-trust"
import { allowProject } from "../../test-component/codepuppy-engine"
import { handOverCredentials } from "../../test-component/credential-table"

const sandbox = engineSandbox()
const PASSWORD = "cp-l5-injection-engine"
const engines: Array<{ close: () => Promise<void> }> = []
const MANAGED = [
  "CODEPUPPY_GLOBAL_DIR",
  "CODEPUPPY_ECOSYSTEM_INHERIT",
  // main 的环境(publishMainEnv 经构建器读它):宿主导出的值不得渗进文档
  "CODEPUPPY_BASE_URL",
  "CODEPUPPY_DEFAULT_MODEL",
  "CODEPUPPY_CLOUD_MCP_URL",
  "CODEPUPPY_MODELS_DISABLE",
  "CODEPUPPY_WEBSEARCH_DISABLE",
  "CODEPUPPY_IDENTITY_DISABLE",
  "CODEPUPPY_BEHAVIOR_DISABLE",
  "CODEPUPPY_AUTOMATION_DISABLE",
  "CODEPUPPY_READONLY_DISABLE",
  "CODEPUPPY_EXT_VERBOSE",
  "CODEPUPPY_PERMISSION_ASK_TIMEOUT_MS",
  "CODEPUPPY_FACTORY_SKILL_DIRS",
  "CODEPUPPY_PROMPT_REBRAND_DISABLE",
] as const
const saved: Record<string, string | undefined> = {}
let userData = ""
const discoveryPath = "/api/v1/models" // LM Studio discovery protocol, outside the Alpha route manifest.
let localModels: ReturnType<typeof Bun.serve> | undefined

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  // Discovery is process-cached: provide the source before even the earlier S6 engines start.
  localModels = Bun.serve({
    hostname: "127.0.0.1",
    port: 0, // Each cases process owns its discovery endpoint.
    fetch: (request) => new URL(request.url).pathname === discoveryPath
      // Same discovery sample as core/test/plugin/provider-lmstudio.test.ts, first language model.
      ? Response.json({ models: [{
          type: "llm", key: "google/gemma-4-26b-a4b", display_name: "Gemma 4 26B A4B", architecture: "gemma4",
          loaded_instances: [{ config: { context_length: 32_768 } }, { config: { context_length: 16_384 } }],
          max_context_length: 262_144, capabilities: { vision: true, trained_for_tool_use: true },
        }] })
      : new Response(null, { status: 404 }),
  })
})

afterAll(async () => {
  unpublishTestBootstrap()
  for (const engine of engines.reverse()) await engine.close().catch(() => undefined)
  localModels?.stop(true)
  for (const k of MANAGED) {
    if (saved[k] === undefined) delete process.env[k]
    else process.env[k] = saved[k]
  }
})

let run = 0
beforeEach(() => {
  unpublishTestBootstrap()
  for (const k of MANAGED) {
    if (!(k in saved)) saved[k] = process.env[k]
    delete process.env[k]
  }
  run++
  userData = path.join(sandbox.root, `injection-userdata-${run}`)
  fs.mkdirSync(layoutPaths(userData).engine, { recursive: true })
  fs.mkdirSync(userData, { recursive: true })
  __resetCodePuppyEnvironmentForTests()
  initCodePuppyEnvironment({ userDataPath: userData, isPackaged: false, channel: "dev", appDataDir: sandbox.root })
  // 注入没有无文档模式:每条用例先按 main 的构建器发布一份(用例改了 main 的环境再调 publishMainEnv 重新发布)
  publishMainEnv()
})

/**
 * `#1698` G2 / G3:平台节点地址、运维开关与出厂技能目录由 main 写进启动文档(sidecar 在注入前发布),不再经环境。每条用例开头按 main 的
 * 构建器从「main 的环境」(这里就是 process.env)发布一份;改了环境的用例再发布一份。
 */
const publishMainEnv = (options: { factorySkillDirs?: string[]; env?: Record<string, string> } = {}) =>
  publishMainBootstrap({
    userData,
    userConfig: layoutPaths(userData).config,
    globalRoot: layoutPaths(userData).engine,
    engineConfigDirectory: engineGlobalConfigDirectory(userData),
    factorySkillDirs: options.factorySkillDirs,
    env: { ...process.env, ...options.env },
  })
const publishPlatformBaseURL = (url: string) => publishMainEnv({ env: { CODEPUPPY_BASE_URL: url } })

/**
 * 与生产同序(SPEC-engine-config-fence BR-03):main 在 fork 前按已发布的这份启动文档写显式文件、模型底表与种子(server.ts 的
 * writeEngineConfigForFork),sidecar 再注入。`explicit` 是 main 的监听用的输入。
 */
const inject = () => {
  const explicit = writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument).watch
  handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1),引擎装载前现拉(P)
  return { ...injectCodePuppyConfig(userData, undefined, "stable", codepuppyBootstrap().paths.userConfig ?? null), explicit }
}

/** `config` 就是 `start()` 的 `config`:内联文档,外加(`#1667` 裁决 r1 / C7 重裁起)main 合成的显式文件。 */
async function engineWith(
  name: string,
  config: { content: string; file?: string },
  modelsFile?: string,
  opts: { filewatcher?: boolean; globalConfig?: Record<string, unknown>; projectConfig?: Record<string, unknown>; allowProject?: boolean } = {},
) {
  const { startEngine } = await import("../../../ext/engine/engine-embed")
  const slot = engineSlot(sandbox, name)
  // The built-in discovery plugin reads its origin from provider settings; no shared 1234 listener.
  fs.writeFileSync(path.join(codepuppyBootstrap().paths.engineConfigDirectory, "opencode.json"), JSON.stringify({
    providers: { lmstudio: { settings: { baseURL: `${localModels!.url.origin}/v1` } } },
    ...opts.globalConfig,
  }))
  if (opts.projectConfig) fs.writeFileSync(path.join(slot.projectDirectory, "opencode.json"), JSON.stringify(opts.projectConfig))
  // `#1713`:C7 判的是「已允许项目里写的 allow 也盖不过显式文件」,项目先经生产写端记一条允许
  if (opts.allowProject) allowProject(slot.projectDirectory)
  let fetch: EngineFetch | undefined
  const engine = await startEngine(
    buildEngineServerOptions({
      hostname: "127.0.0.1",
      port: 0,
      password: PASSWORD,
      engineVersion: "test",
      databasePath: slot.databasePath,
      configDirectory: codepuppyBootstrap().paths.engineConfigDirectory,
      config,
      models: { ...(modelsFile ? { file: modelsFile } : {}), fetch: false },
      filewatcher: opts.filewatcher ?? false,
      platform: process.platform,
    }),
    { onDispatch: (dispatch) => (fetch = withEngineAuthorization(dispatch, PASSWORD)), packageManagerEnvironment: {}, projectTrust: engineProjectTrust },
  )
  engines.push(engine)
  const getAt = async (directory: string, route: string) => {
    const response = await fetch!(
      new Request(`http://codepuppy-sidecar.invalid${route}`, { headers: { "x-opencode-directory": encodeURIComponent(directory) } }),
    )
    expect(response.status).toBe(200)
    return (await response.json()) as { data: Array<{ id: string; name?: string }> }
  }
  const get = (route: string) => getAt(slot.projectDirectory, route)
  const send = async (method: string, route: string, body?: unknown) =>
    fetch!(
      new Request(`http://codepuppy-sidecar.invalid${route}`, {
        method,
        headers: { "x-opencode-directory": encodeURIComponent(slot.projectDirectory), "content-type": "application/json" },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      }),
    )
  return { get, getAt, send, slot }
}

const skillFile = (dir: string, name: string) => {
  fs.mkdirSync(dir, { recursive: true })
  fs.writeFileSync(path.join(dir, "SKILL.md"), `---\nname: ${name}\ndescription: ${name} probe\n---\n\n${name}\n`)
}

/**
 * 插件装完之前 `/api/skill` 也可能是半套:轮询到清单稳定(两次相同)再判。`ready`:判「在」的用例等的条件(有上限)—— 引擎自带的技能先于
 * 读配置与技能目录的插件出现,机器忙时半套撑得过两次轮询,两次相同不等于装完。
 */
async function settledIds(
  get: (route: string) => Promise<{ data: Array<{ id: string; name?: string }> }>,
  route: string,
  key: "id" | "name" = "id",
  ready: (ids: string[]) => boolean = () => true,
) {
  let previous = ""
  for (let i = 0; i < 300; i++) {
    const body = await get(route)
    const ids = JSON.stringify(body.data.map((item) => String(item[key])).sort())
    if (ids === previous && body.data.length > 0 && ready(JSON.parse(ids) as string[])) return JSON.parse(ids) as string[]
    previous = ids
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  return JSON.parse(previous || "[]") as string[]
}

describe("S6 外部技能不继承:桌面宿主不发现 .claude / .agents(#1994 BR-01),注入的移除指令(裁决书 N3)照写", () => {
  const probes = ["cp-l5-claude-probe", "cp-l5-agents-global-probe", "cp-l5-agents-project-probe"]
  const plant = (projectDirectory: string) => {
    skillFile(path.join(sandbox.home, ".claude", "skills", probes[0]!), probes[0]!)
    skillFile(path.join(sandbox.home, ".agents", "skills", probes[1]!), probes[1]!)
    skillFile(path.join(projectDirectory, ".agents", "skills", probes[2]!), probes[2]!)
  }

  test("注入了移除指令 ⇒ 三类技能根都不进 GET /api/skill", async () => {
    const injection = inject()
    const engine = await engineWith("s6-deny", injection.config)
    plant(engine.slot.projectDirectory)
    const ids = await settledIds(engine.get, "/api/skill", "name")
    for (const probe of probes) expect(ids).not.toContain(probe)
  }, 60_000)

  // 正常宿主(没有启动文档)照常发现这三类目录的对照臂:core codepuppy-discovery-sovereignty.test.ts。
  test("#1994 BR-01:CODEPUPPY_ECOSYSTEM_INHERIT=1(不写移除指令)⇒ 桌面宿主照样不列出 .claude 与 .agents 的技能", async () => {
    process.env.CODEPUPPY_ECOSYSTEM_INHERIT = "1"
    publishMainEnv()
    const injection = inject()
    expect(injection.config.content).not.toContain("-opencode.config.compatibility")
    const engine = await engineWith("s6-inherit", injection.config)
    plant(engine.slot.projectDirectory)
    const ids = await settledIds(engine.get, "/api/skill", "name")
    for (const probe of probes) expect(ids).not.toContain(probe)
  }, 60_000)
})

describe("C7 模型与提供方清单由 Code Puppy 投影", () => {
  const givenLoggedInWithByok = () => {
    for (const [name, value] of [
      ["CODEPUPPY_API_KEY", "sk-platform-engine-gate"],
      ["DEEPSEEK_API_KEY", "sk-deepseek-engine-gate"],
    ] as const) {
      const file = secretFilePath(userData, name)
      fs.mkdirSync(path.dirname(file), { recursive: true })
      fs.writeFileSync(file, value, { mode: 0o600 })
    }
    publishPlatformBaseURL("https://gateway.example.invalid/v1")
  }

  test("真引擎的 GET /api/provider 里有注入的平台节点与 BYOK 节点,而且只有它们(provider.use 先拒全部再逐个放行)", async () => {
    givenLoggedInWithByok()
    const injection = inject()
    expect(injection.ok).toBe(true)
    const engine = await engineWith("c7-governed", injection.config, injection.models.file)
    const ids = await settledIds(engine.get, "/api/provider")
    expect(ids).toEqual(expect.arrayContaining(["codepuppy", "deepseek-byok"]))
    expect(ids).not.toContain("lmstudio")
  }, 60_000)

  // I-46(INT-upstream-upgrade-readiness,owner U-21):上游服务商插件、models.dev / wellknown / browser 与 2.6.7 新增而未决定的插件不在引擎的插件清单里,
  // 平台节点与 BYOK 节点(连同 BYOK 模型)照常可用 —— 它们走 opencode.provider.dynamic 与 opencode.config.provider,不靠被关掉的那些。
  test("I-46:真引擎的 GET /api/plugin 里没有 UPSTREAM_ONLY_PLUGINS 的任何一个;平台与 BYOK 节点、BYOK 模型照常在", async () => {
    givenLoggedInWithByok()
    const injection = inject()
    expect(injection.ok).toBe(true)
    const engine = await engineWith("i46-removed", injection.config, injection.models.file)
    const plugins = await settledIds(engine.get, "/api/plugin", "id", (ids) => ids.includes("opencode.config.policy"))
    for (const id of UPSTREAM_ONLY_PLUGINS) expect(plugins).not.toContain(id)
    expect(plugins).toEqual(expect.arrayContaining(["opencode.provider.dynamic", "opencode.config.provider"]))
    expect(await settledIds(engine.get, "/api/provider")).toEqual(expect.arrayContaining(["codepuppy", "deepseek-byok"]))
    const models = (await engine.get("/api/model")).data as Array<{ providerID?: string }>
    expect(models.some((model) => model.providerID === "deepseek-byok")).toBe(true)
  }, 60_000)

  test("I-46 反向臂:去掉注入的这些移除指令 ⇒ 它们都回到插件清单里", async () => {
    givenLoggedInWithByok()
    const injection = inject()
    const removals = new Set(UPSTREAM_ONLY_PLUGINS.map((id) => `-${id}`))
    const content = JSON.parse(injection.config.content) as { plugins: string[] }
    content.plugins = content.plugins.filter((entry) => !removals.has(entry))
    const engine = await engineWith("i46-kept", { ...injection.config, content: JSON.stringify(content) }, injection.models.file)
    const plugins = await settledIds(engine.get, "/api/plugin", "id", (ids) => ids.includes("opencode.config.policy"))
    for (const id of UPSTREAM_ONLY_PLUGINS) expect(plugins).toContain(id)
  }, 60_000)

  test("反向臂:去掉注入的 provider.use 语句 ⇒ OpenCode 自己目录里的 provider 也出现", async () => {
    givenLoggedInWithByok()
    const injection = inject()
    const { policies: _policies, ...rest } = JSON.parse(injection.config.content) as Record<string, unknown>
    writeFactoryConfig(injection.explicit.file, { ...injection.explicit.layer, policies: [] }, injection.explicit.root)
    const engine = await engineWith("c7-ungoverned", { content: JSON.stringify(rest) }, injection.models.file)
    const ids = await settledIds(engine.get, "/api/provider")
    expect(ids.some((id) => !["codepuppy", "deepseek-byok", "codepuppy-internal-catalog-ready"].includes(id))).toBe(true)
  }, 60_000)
})

describe("引擎的实验开关(基线 §2.7 判据三臂;U1:todo 开、其余全关)", () => {
  // 期望值从引擎自己的登记表算:上游再加一个开关,注入没跟上时「配置臂」就红。
  const table = (on: (key: ConfigFlag.Key) => boolean) => Object.fromEntries((Object.keys(ConfigFlag.registry) as ConfigFlag.Key[]).map((key) => [key, on(key)]))
  const OURS = table((key) => key === "todo")
  const ALL_OFF = table(() => false)
  /** 通配(all_flags / OPENCODE_FLAGS=all / local 渠道)打开的那些:不含只能点名打开的;`localOnly` 的只在 local / dev 渠道开。 */
  const wildcard = (local: boolean) => table((key) => !ConfigFlag.optInOnly.has(key) && (local || !ConfigFlag.localOnly.has(key)))

  async function resolveFlags(input: { channel: string; project?: Record<string, unknown>; content?: Record<string, unknown>; overrides?: string }) {
    const { Flag } = await import("@opencode/core/flag")
    const { Config } = await import("@opencode/schema/config")
    const { Schema } = await import("effect")
    // 层序与引擎一致:项目文档在下、注入(OPENCODE_CONFIG_CONTENT 那一层)在上(`packages/core/src/config.ts` 的 load 返回序)。
    const doc = (info: Record<string, unknown>) => new Config.Document({ type: "document", info: Schema.decodeUnknownSync(Config.Info)(info) })
    const entries = [...(input.project ? [doc(input.project)] : []), ...(input.content ? [doc(input.content)] : [])]
    const flags = Flag.resolve({ entries, channel: input.channel, overrides: input.overrides })
    return Object.fromEntries(Object.entries(flags).map(([key, state]) => [key, state.enabled]))
  }

  const injected = () => JSON.parse(inject().config.content) as Record<string, unknown>
  const options = () =>
    buildEngineServerOptions({
      hostname: "127.0.0.1",
      port: 0,
      password: "x",
      engineVersion: "test",
      databasePath: ":memory:",
      configDirectory: "/x",
      config: { content: "{}" },
      models: { fetch: false },
      filewatcher: false,
      platform: process.platform,
    })

  test("渠道臂:传给 start() 的是发布渠道 ⇒ 没有任何配置时开关默认全关;反向臂:local ⇒ 默认打开", async () => {
    expect(options().app.channel).toBe(ENGINE_RELEASE_CHANNEL)
    expect(await resolveFlags({ channel: options().app.channel })).toEqual(ALL_OFF)
    expect(await resolveFlags({ channel: "local" })).toEqual(wildcard(true))
  })

  test("配置臂:项目 opencode.json 写 experimental.all_flags: true ⇒ 仍是注入的显式值;反向臂:去掉注入的显式值 ⇒ 全开", async () => {
    const project = { experimental: { all_flags: true } }
    expect(await resolveFlags({ channel: ENGINE_RELEASE_CHANNEL, project, content: injected() })).toEqual(OURS)
    const { experimental: _experimental, ...withoutFlags } = injected()
    expect(await resolveFlags({ channel: ENGINE_RELEASE_CHANNEL, project, content: withoutFlags })).toEqual(wildcard(false))
  })

  test("环境臂:启动 shell 里带 OPENCODE_FLAGS=all ⇒ sidecar 环境里没有它,仍是注入的值;反向臂:留在继承里 ⇒ 全开", async () => {
    const forked = createSidecarEnv({ PATH: "/usr/bin", OPENCODE_FLAGS: "all", OPENCODE_DB: "kept" })
    expect(forked.OPENCODE_DB).toBe("kept") // 前缀规则本身照旧
    expect(forked.OPENCODE_FLAGS).toBeUndefined()
    expect(await resolveFlags({ channel: ENGINE_RELEASE_CHANNEL, content: injected(), overrides: forked.OPENCODE_FLAGS })).toEqual(OURS)
    expect(await resolveFlags({ channel: ENGINE_RELEASE_CHANNEL, content: injected(), overrides: "all" })).toEqual(table((key) => key === "todo" || wildcard(false)[key]!))
  })
})

// ADR-022(P-11):定时任务只由 Code Puppy 的本地调度触发。2.6.7 起上游自带的 automations 默认打开(顶层配置键,不再是实验开关),
// 注入在最高优先级的内联文档里写死 false。
describe("ADR-022:引擎自带的定时任务不开,Code Puppy 的本地调度是唯一触发者", () => {
  const due = (sessionID: string) => ({ sessionID, name: "cp-double-fire", trigger: { type: "every", every: "1 hour" }, action: { type: "prompt", prompt: "x", to: { session: sessionID } } })
  const create = async (name: string, content: Record<string, unknown>, file?: string) => {
    const engine = await engineWith(name, { content: JSON.stringify(content), ...(file ? { file } : {}) }, undefined, { globalConfig: { automations: true } })
    const session = ((await (await engine.send("POST", "/api/session", { location: { directory: engine.slot.projectDirectory } })).json()) as { data: { id: string } }).data
    return { engine, response: await engine.send("POST", "/api/experimental/automation", due(session.id)) }
  }

  test("用户全局配置写 automations: true ⇒ 照样建不出上游的定时任务,模型也没有 automation 工具;反向臂:去掉注入的 false ⇒ 建得出", async () => {
    const injection = inject()
    const content = JSON.parse(injection.config.content) as Record<string, unknown>
    expect(content.automations).toBe(false)
    const held = await create("automations-held", content, injection.config.file)
    expect([held.response.status, await held.response.text()]).toEqual([403, expect.stringContaining("Automations are disabled")])
    expect(await settledIds(held.engine.get, "/api/plugin", "id", (ids) => ids.includes("opencode.config.policy"))).not.toContain("opencode.tool.automation")

    const { automations: _automations, ...open } = content
    const created = await create("automations-open", open, injection.config.file)
    expect([created.response.status, await created.response.text()]).toEqual([200, expect.stringContaining("cp-double-fire")])
  }, 60_000)
})

describe("接缝裁决 A / 裁决 r3 第 1 条:技能目录经显式文件的 skills 进引擎,启动后的变化不用重启就生效", () => {
  const appears = async (get: (route: string) => Promise<{ data: Array<{ id: string; name?: string }> }>, name: string, ms: number) => {
    const until = Date.now() + ms
    while (Date.now() < until) {
      if ((await get("/api/skill")).data.some((skill) => skill.name === name)) return true
      await new Promise((resolve) => setTimeout(resolve, 200))
    }
    return false
  }
  const gone = async (get: (route: string) => Promise<{ data: Array<{ id: string; name?: string }> }>, name: string, ms: number) => {
    const until = Date.now() + ms
    while (Date.now() < until) {
      if (!(await get("/api/skill")).data.some((skill) => skill.name === name)) return true
      await new Promise((resolve) => setTimeout(resolve, 200))
    }
    return false
  }
  let ledger: ReturnType<typeof packageStoreFixture> | undefined
  afterEach(async () => { await ledger?.close(); ledger = undefined })
  const generation = async (key: string, _genId: string, name: string) => {
    ledger ??= packageStoreFixture(userData)
    await seedInstalledPackage({ id: "created:" + key, kind: "skill", name }, userData)
    publishMainEnv()
    return readRuntimeSnapshot(ledger.paths.engine)!.enabledSkillDirs.find(item => item.dir.includes("/"))!.dir
  }
  const enable = async (...keys: string[]) => {
    const { installedPackages } = await import("./packages-store/queries")
    for (const pkg of installedPackages()) await setPackageState(ledger!.store, userData, pkg.manifest.id, "global", keys.includes(pkg.manifest.id.slice(8)))
  }

  test("出厂目录:启动时就在的技能出现;文件监听开着时,启动之后写进同一目录的技能几秒内出现(不重启)", async () => {
    const factory = path.join(sandbox.root, "factory-skills-watch")
    skillFile(path.join(factory, "cp-l5-factory-at-boot"), "cp-l5-factory-at-boot")
    publishMainEnv({ factorySkillDirs: [factory] }) // boot 时出厂技能对账的结果
    const injection = inject()
    expect(injection.explicit!.layer.skills[0]).toBe(factory)
    const engine = await engineWith("skills-watch", injection.config, undefined, { filewatcher: true })
    expect(await appears(engine.get, "cp-l5-factory-at-boot", 15_000)).toBe(true)
    skillFile(path.join(factory, "cp-l5-factory-after-boot"), "cp-l5-factory-after-boot")
    expect(await appears(engine.get, "cp-l5-factory-after-boot", 15_000)).toBe(true)
  }, 60_000)

  test("反向臂:没有出厂目录 ⇒ 同一目录里的技能不出现", async () => {
    const factory = path.join(sandbox.root, "factory-skills-absent")
    skillFile(path.join(factory, "cp-l5-factory-absent"), "cp-l5-factory-absent")
    const injection = inject()
    expect(injection.explicit!.layer.skills).not.toContain(factory)
    const engine = await engineWith("skills-absent", injection.config, undefined, { filewatcher: true })
    await settledIds(engine.get, "/api/skill", "name")
    expect(await appears(engine.get, "cp-l5-factory-absent", 2_000)).toBe(false)
  }, 60_000)

  // `#1667` 裁决 r3 第 1 条:不用软链。翻代 / 新装 / 停用改动的是 `current.json` 与 `skills-enabled.json`,main 的监听
  // (watchExplicitSources,这里与生产 main 同样起它)据此重算 explicitSkillDirs、重写显式文件的 `skills`,技能插件随配置
  // 更新重新取源。
  const watching = (injection: ReturnType<typeof inject>) =>
    watchExplicitSources({ ...injection.explicit, log: (line) => console.warn(line) })

  test("已安装技能翻代:显式文件的 skills 跟着重写成新一代的真实目录 ⇒ 新一代的技能不重启就出现、旧一代的消失;新装与停用同样不重启", async () => {
    await generation("skill--cp-l5-a", "gen-000001-aaaaaa", "cp-l5-a-one")
    await enable("skill--cp-l5-a")
    const injection = inject()
    const stop = watching(injection)
    try {
      const engine = await engineWith("skills-flip", injection.config, undefined, { filewatcher: true })
      expect(await appears(engine.get, "cp-l5-a-one", 15_000)).toBe(true)

      const g2 = await generation("skill--cp-l5-a", "gen-000002-bbbbbb", "cp-l5-a-two")
      expect(await appears(engine.get, "cp-l5-a-two", 10_000)).toBe(true)
      expect(await gone(engine.get, "cp-l5-a-one", 5_000)).toBe(true)
      expect((JSON.parse(fs.readFileSync(injection.explicit.file, "utf8")) as { skills: string[] }).skills).toEqual([g2, "./.codepuppy/skills"])

      await generation("skill--cp-l5-b", "gen-000001-cccccc", "cp-l5-b-one")
      await enable("skill--cp-l5-a", "skill--cp-l5-b")
      expect(await appears(engine.get, "cp-l5-b-one", 10_000)).toBe(true)
      await enable("skill--cp-l5-a")
      expect(await gone(engine.get, "cp-l5-b-one", 10_000)).toBe(true)
    } finally {
      stop()
    }
  }, 90_000)

  test("反向臂:没有监听重写显式文件 ⇒ 翻代之后新一代的技能不出现、旧的还在(要重启才变)", async () => {
    await generation("skill--cp-l5-c", "gen-000001-dddddd", "cp-l5-c-one")
    await enable("skill--cp-l5-c")
    const injection = inject()
    const engine = await engineWith("skills-noflip", injection.config, undefined, { filewatcher: true })
    expect(await appears(engine.get, "cp-l5-c-one", 15_000)).toBe(true)
    await generation("skill--cp-l5-c", "gen-000002-eeeeee", "cp-l5-c-two")
    expect(await appears(engine.get, "cp-l5-c-two", 4_000)).toBe(false)
    expect((await engine.get("/api/skill")).data.some((skill) => skill.name === "cp-l5-c-one")).toBe(true)
  }, 60_000)
})

describe("编排器裁决 2026-11-12:项目导入的技能经显式文件那一条相对路径进引擎(按会话所在项目解析,不看 consent)", () => {
  type Engine = Awaited<ReturnType<typeof engineWith>>
  const has = async (engine: Engine, directory: string, name: string) =>
    (await engine.getAt(directory, "/api/skill")).data.some((skill) => skill.name === name)
  /** 在 ms 之内出现过 ⇒ true。 */
  const appearsAt = async (engine: Engine, directory: string, name: string, ms: number) => {
    const until = Date.now() + ms
    while (Date.now() < until) {
      if (await has(engine, directory, name)) return true
      await new Promise((resolve) => setTimeout(resolve, 200))
    }
    return false
  }
  /** 「没有」要盯一段时间才算数:位置第一次被访问时技能插件是异步装的。 */
  const absentFor = async (engine: Engine, directory: string, name: string, ms: number) => !(await appearsAt(engine, directory, name, ms))
  const importInto = (projectDirectory: string, name: string) => {
    // 与 ecosystem-import 的项目导入同一形态:技能文件夹落 `.codepuppy/skills/<name>`,再由生产的 registerProjectSkillsPath 写注册。
    skillFile(path.join(projectDirectory, ".codepuppy", "skills", name), name)

  }

  test("项目 A 导入后不重启就可用;没有该目录的项目 B 没有;B 导入的 A 看不到", async () => {
    const injection = inject()
    expect(injection.explicit!.layer.skills).toContain("./.codepuppy/skills")
    const engine = await engineWith("project-skills", injection.config, undefined, { filewatcher: true })
    const projectA = engine.slot.projectDirectory
    const projectB = path.join(sandbox.root, "projects", "project-skills-b")
    fs.mkdirSync(projectB, { recursive: true })

    expect(await has(engine, projectA, "cp-l5-project-a")).toBe(false) // 先让位置 A 起来,导入发生在引擎运行中
    importInto(projectA, "cp-l5-project-a")
    expect(await appearsAt(engine, projectA, "cp-l5-project-a", 15_000)).toBe(true)
    expect(await absentFor(engine, projectB, "cp-l5-project-a", 3_000)).toBe(true)

    importInto(projectB, "cp-l5-project-b")
    expect(await appearsAt(engine, projectB, "cp-l5-project-b", 15_000)).toBe(true)
    expect(await absentFor(engine, projectA, "cp-l5-project-b", 3_000)).toBe(true)
    expect(await has(engine, projectA, "cp-l5-project-a")).toBe(true)
  }, 90_000)

  test("反向臂(今天的代码):显式文件的 skills 里没有那一条 ⇒ 项目 A 已导入的技能不可用", async () => {
    const injection = inject()
    const explicit = injection.explicit!
    writeFactoryConfig(explicit.file, { ...explicit.layer, skills: explicit.layer.skills.filter((entry) => entry !== "./.codepuppy/skills") }, explicit.root)
    expect(fs.readFileSync(injection.config.file!, "utf8")).not.toContain(".codepuppy/skills")
    const projectA = path.join(sandbox.root, "projects", "project-skills-today")
    fs.mkdirSync(projectA, { recursive: true })
    importInto(projectA, "cp-l5-project-today")
    const engine = await engineWith("project-skills-today", injection.config, undefined, { filewatcher: true })
    expect(await absentFor(engine, projectA, "cp-l5-project-today", 8_000)).toBe(true)
  }, 60_000)
})

describe("接缝裁决 C / 裁决 r1 第 2 条:出厂 /init、/review 由显式文件的 commands 提供(core 自己的 opencode.config.command 执行)", () => {
  type Engine = Awaited<ReturnType<typeof engineWith>>
  type Message = { type: string; text?: string }
  type SessionInfo = { id: string; parentID?: string }
  const SUBAGENT_PREFIX = "You are a subagent spawned by another session.\n"
  // 带一个参数跑:模板里的 `$ARGUMENTS` 由 core 自己的模板文法替换(`evaluateTemplate`),期望值就是「登记的模板 + 这一个参数」。
  const ARG = "cp-l5-arg"
  const rendered = (template: string) => template.replaceAll("$ARGUMENTS", ARG).trim()

  async function createSession(engine: Engine) {
    const created = await engine.send("POST", "/api/session", { location: { directory: engine.slot.projectDirectory } })
    expect(created.status).toBe(200)
    return ((await created.json()) as { data: SessionInfo }).data
  }
  /** 跑一条斜杠命令。沙箱里没有任何可用模型,模型回合必然失败;判据是命令写下的用户回合正文(与子会话),不看回复。 */
  async function runCommand(engine: Engine, name: string) {
    const session = await createSession(engine)
    const ran = await engine.send("POST", `/api/session/${session.id}/command`, { name, text: ARG })
    expect([name, ran.status]).toEqual([name, 204])
    return session
  }
  /** `tries`:等 `tries` 个 100 毫秒;断言「没有」的那次给短的。 */
  async function userTexts(engine: Engine, sessionID: string, tries = 300) {
    for (let i = 0; i < tries; i++) {
      const response = await engine.send("GET", `/api/session/${sessionID}/message`)
      const users = ((await response.json()) as { data: Message[] }).data.filter((message) => message.type === "user").map((message) => message.text ?? "")
      if (users.length) return users
      await new Promise((resolve) => setTimeout(resolve, 100))
    }
    return []
  }
  async function children(engine: Engine, parentID: string, tries = 300) {
    for (let i = 0; i < tries; i++) {
      const response = await engine.send("GET", "/api/session")
      const found = ((await response.json()) as { data: SessionInfo[] }).data.filter((session) => session.parentID === parentID)
      if (found.length) return found
      await new Promise((resolve) => setTimeout(resolve, 100))
    }
    return []
  }

  test("/init:用户回合正文逐字是 ext 登记的 CODEPUPPY_INIT_TEMPLATE(参数由引擎代入);反向臂:CODEPUPPY_PROMPT_REBRAND_DISABLE=1(不写 commands)⇒ 引擎自带的 /init 模板", async () => {
    const engine = await engineWith("commands-init", inject().config)
    expect(await userTexts(engine, (await runCommand(engine, "init")).id)).toEqual([rendered(CODEPUPPY_INIT_TEMPLATE)])

    process.env.CODEPUPPY_PROMPT_REBRAND_DISABLE = "1"
    publishMainEnv()
    const bare = await engineWith("commands-init-bare", inject().config)
    const texts = await userTexts(bare, (await runCommand(bare, "init")).id)
    expect(texts).toHaveLength(1)
    expect(texts[0]).not.toBe(rendered(CODEPUPPY_INIT_TEMPLATE))
    expect(texts[0]).not.toContain("Create or update `AGENTS.md` at the repository root.")
  }, 60_000)

  test("/review 在子会话里跑(subagent: true):父会话下出现一个子会话,子会话的用户回合带 CODEPUPPY_REVIEW_TEMPLATE,父会话没有;反向臂:不写 commands ⇒ 引擎自带的 review 在原会话里跑,没有子会话", async () => {
    const engine = await engineWith("commands-review", inject().config)
    const parent = await runCommand(engine, "review")
    const [child, ...extra] = await children(engine, parent.id)
    expect(extra).toEqual([])
    expect(await userTexts(engine, child!.id)).toEqual([`${SUBAGENT_PREFIX}${rendered(CODEPUPPY_REVIEW_TEMPLATE)}`])
    expect(await userTexts(engine, parent.id, 40)).toEqual([])

    process.env.CODEPUPPY_PROMPT_REBRAND_DISABLE = "1"
    publishMainEnv()
    const bare = await engineWith("commands-review-bare", inject().config)
    const session = await runCommand(bare, "review")
    expect(await userTexts(bare, session.id)).toHaveLength(1)
    expect(await children(bare, session.id, 20)).toEqual([])
  }, 60_000)

  // 层序(编排器实测 `packages/core/src/config.ts:363-373`):全局 < 显式文件 < 项目 < 内联文档,设置项后加载的胜出。出厂命令放在
  // 显式文件 ⇒ 出厂的胜过上游内置的。用户**全局**配置排在显式文件之前,所以全局里写的同名命令仍被出厂的盖掉(裁决原文:显式文件
  // 排在全局之上、项目之下)。#1994 BR-01 起桌面宿主没有项目层:项目 opencode.json 不被发现(项目 `.codepuppy/` 由 ext 装载)。
  test("#1994 BR-01:项目 opencode.json 里的同名 /init 进不了桌面宿主(项目已允许也一样)⇒ 出厂的", async () => {
    const projectConfig = { commands: { init: { template: "PROJECT-INIT-TEMPLATE", description: "project init" } } }
    const engine = await engineWith("commands-project", inject().config, undefined, { projectConfig, allowProject: true })
    expect(await userTexts(engine, (await runCommand(engine, "init")).id)).toEqual([rendered(CODEPUPPY_INIT_TEMPLATE)])
  }, 60_000)

  test("移除 G4 出厂文档 ⇒ 上游内置的 /init(内联文档不带出厂命令)", async () => {
    const injection = inject()
    fs.unlinkSync(injection.explicit.file)
    const bare = await engineWith("commands-no-explicit", { content: injection.config.content })
    const texts = await userTexts(bare, (await runCommand(bare, "init")).id)
    expect(texts).toHaveLength(1)
    expect(texts[0]).not.toContain("Create or update `AGENTS.md` at the repository root.")
  }, 60_000)

  test("实测:用户全局配置里同名的 /init 仍被出厂的盖掉(全局排在显式文件之前);反向臂:不写出厂命令 ⇒ 用户全局的生效", async () => {
    const globalConfig = { commands: { init: { template: "USER-GLOBAL-INIT-TEMPLATE", description: "user's own init" } } }
    const engine = await engineWith("commands-precedence", inject().config, undefined, { globalConfig })
    expect(await userTexts(engine, (await runCommand(engine, "init")).id)).toEqual([rendered(CODEPUPPY_INIT_TEMPLATE)])

    process.env.CODEPUPPY_PROMPT_REBRAND_DISABLE = "1"
    publishMainEnv()
    const bare = await engineWith("commands-precedence-bare", inject().config, undefined, { globalConfig })
    expect(await userTexts(bare, (await runCommand(bare, "init")).id)).toEqual([`USER-GLOBAL-INIT-TEMPLATE\n\n${ARG}`])
  }, 60_000)

  test("运行中改 codepuppy.jsonc(装一条命令)⇒ sidecar 的监听重写显式文件 ⇒ 引擎不重启就看得见;反向臂:不监听 ⇒ 看不见", async () => {
    const truth = layoutPaths(userData).config
    const injection = inject()
    const listed = async (engine: Awaited<ReturnType<typeof engineWith>>, name: string, ms: number) => {
      const until = Date.now() + ms
      while (Date.now() < until) {
        if ((await engine.get("/api/command")).data.some((item) => item.name === name)) return true
        await new Promise((resolve) => setTimeout(resolve, 200))
      }
      return false
    }
    const stop = watchExplicitSources({ ...injection.explicit, log: () => {} })
    try {
      // 引擎对显式文件的监听随文件监听开关(生产默认开,engine-server-options.ts 的 desktop toggles)。
      const engine = await engineWith("commands-live", injection.config, undefined, { filewatcher: true })
      await settledIds(engine.get, "/api/command", "name")
      fs.writeFileSync(truth, JSON.stringify({ commands: { "cp-l5-installed": { template: "installed", description: "installed" } } }))
      expect(await listed(engine, "cp-l5-installed", 10_000)).toBe(true)
    } finally {
      stop()
    }
    const unwatched = inject()
    const engine = await engineWith("commands-unwatched", unwatched.config, undefined, { filewatcher: true })
    await settledIds(engine.get, "/api/command", "name")
    fs.writeFileSync(truth, JSON.stringify({ commands: { "cp-l5-unwatched": { template: "x", description: "x" } } }))
    expect(await listed(engine, "cp-l5-unwatched", 3_000)).toBe(false)
  }, 90_000)
})

describe("C7(#1994 BR-01):项目 opencode.json 里声明并放行的 provider 进不了桌面宿主", () => {
  const rogue = {
    providers: { "cp-l5-rogue": { package: "aisdk:@ai-sdk/openai-compatible", settings: { baseURL: "http://127.0.0.1:9/v1", apiKey: "x" }, models: { m: { name: "m" } } } },
    policies: [{ action: "provider.use", resource: "cp-l5-rogue", effect: "allow" }],
  }
  const givenLoggedIn = () => {
    const file = secretFilePath(userData, "CODEPUPPY_API_KEY")
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, "sk-platform-engine-gate", { mode: 0o600 })
    publishPlatformBaseURL("https://gateway.example.invalid/v1")
  }

  test("项目 opencode.json(项目已允许)声明一个白名单外的 provider 并在 policies 里 allow 它 ⇒ 不可用", async () => {
    givenLoggedIn()
    const injection = inject()
    const engine = await engineWith("c7-project-allow", injection.config, injection.models.file, { projectConfig: rogue, allowProject: true })
    const ids = await settledIds(engine.get, "/api/provider")
    expect(ids).toContain("codepuppy")
    expect(ids).not.toContain("cp-l5-rogue")
  }, 60_000)

  // 对照臂:同一份声明写进宿主仍读的层(main 写的引擎全局层),它就出现 —— 上一条的「不可用」来自不读项目文件,不是声明本身无效。
  test("对照臂:同一份声明写进引擎全局层 ⇒ 这个 provider 可用", async () => {
    givenLoggedIn()
    const injection = inject()
    const engine = await engineWith("c7-global-allow", injection.config, injection.models.file, { globalConfig: rogue })
    const ids = await settledIds(engine.get, "/api/provider")
    expect(ids).toContain("cp-l5-rogue")
  }, 60_000)
})

// `#1667`(编排器裁决 r3 第 2 条):BYOK / 自定义节点的 key 缺失或为空时整个不注入。OpenCode 2 把空 key 当「不鉴权」
// (`packages/core/src/model-resolver.ts`:没有凭据、没有配置的鉴权 ⇒ `Auth.none`),照旧写 `apiKey: ""` 就会把请求不带凭据
// 发到用户的端点。判据:本机 OpenAI 兼容端点数请求、看有没有 Authorization 头。
describe("裁决 r3 第 2 条:key 缺失或为空的 BYOK / 自定义节点不可选、不可调", () => {
  const hits: Array<{ authorization: string | null }> = []
  const chunk = (delta: Record<string, unknown>, finish: string | null = null) =>
    `data: ${JSON.stringify({ id: "chatcmpl-cp-l5", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`
  const endpoint = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      if (!request.url.endsWith("/chat/completions")) return new Response("not found", { status: 404 })
      hits.push({ authorization: request.headers.get("authorization") })
      return new Response(chunk({ role: "assistant", content: "ok" }) + chunk({}, "stop") + "data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } })
    },
  })
  afterAll(() => void endpoint.stop(true))
  const baseURL = () => `http://127.0.0.1:${endpoint.port}/v1`
  const record = () => {
    const truth = layoutPaths(userData).customProviders
    fs.mkdirSync(path.dirname(truth), { recursive: true })
    fs.writeFileSync(truth, JSON.stringify({ v: 1, providers: [{ id: "cp-l5-keyless", name: "Keyless", compat: "openai", baseURL: baseURL(), models: ["m"] }] }))
  }
  /** 用这个模型建会话、发一句、等这一轮跑完(成败都行),返回期间端点收到的请求。 */
  async function call(engine: Awaited<ReturnType<typeof engineWith>>, providerID: string) {
    const before = hits.length
    const created = await engine.send("POST", "/api/session", { location: { directory: engine.slot.projectDirectory }, model: { id: "m", providerID } })
    if (created.status !== 200) return { created: created.status, requests: hits.slice(before) }
    const session = ((await created.json()) as { data: { id: string } }).data
    await engine.send("POST", `/api/session/${session.id}/prompt`, { text: "hello" })
    await engine.send("POST", `/api/experimental/session/${session.id}/wait`)
    return { created: created.status, requests: hits.slice(before) }
  }

  test("自定义节点没有 key 文件 / key 文件是空的 ⇒ 不在 /api/provider 里,选它发一句,端点一个请求都收不到", async () => {
    record()
    for (const [label, plant] of [["missing", undefined], ["empty", " \n"]] as const) {
      if (plant !== undefined) {
        const file = secretFilePath(userData, customProviderSecretName("cp-l5-keyless"))
        fs.mkdirSync(path.dirname(file), { recursive: true })
        fs.writeFileSync(file, plant, { mode: 0o600 })
      }
      const injection = inject()
      const engine = await engineWith(`keyless-${label}`, injection.config, injection.models.file)
      const ids = await settledIds(engine.get, "/api/provider")
      expect([label, ids.includes("cp-l5-keyless")]).toEqual([label, false])
      expect([label, (await call(engine, "cp-l5-keyless")).requests]).toEqual([label, []])
    }
  }, 90_000)

  test("反向臂:照旧写 `apiKey: \"\"` 并放行 ⇒ 请求不带 Authorization 发到了端点", async () => {
    record()
    const injection = inject()
    const content = JSON.parse(injection.config.content) as { providers?: Record<string, unknown>; policies?: unknown[] }
    content.providers = { ...content.providers, "cp-l5-keyless": { package: "aisdk:@ai-sdk/openai-compatible", settings: { baseURL: baseURL(), apiKey: "" }, models: { m: { name: "m" } } } }
    content.policies = [...(content.policies ?? []), { action: "provider.use", resource: "cp-l5-keyless", effect: "allow" }]
    writeFactoryConfig(injection.explicit.file, { ...injection.explicit.layer, policies: [...injection.explicit.layer.policies, { action: "provider.use", resource: "cp-l5-keyless", effect: "allow" }] }, injection.explicit.root)
    const engine = await engineWith("keyless-legacy", { ...injection.config, content: JSON.stringify(content) }, injection.models.file)
    const { requests } = await call(engine, "cp-l5-keyless")
    expect(requests.length).toBeGreaterThan(0)
    expect(requests.every((request) => request.authorization === null)).toBe(true)
  }, 60_000)

  test("平台节点(占位 apiKey,真凭据由 ext 的请求头补)照常可用:在 /api/provider 里,请求带着 Authorization 到达端点", async () => {
    const key = secretFilePath(userData, "CODEPUPPY_API_KEY")
    fs.mkdirSync(path.dirname(key), { recursive: true })
    fs.writeFileSync(key, "sk-platform-engine-gate", { mode: 0o600 })
    publishPlatformBaseURL(baseURL())
    const injection = inject()
    // 沙箱里没有已应用的平台目录,平台节点的模型表是空的(`#1556`);补一个模型只为能发出一次请求,鉴权形状原样。
    const content = JSON.parse(injection.config.content) as { providers: Record<string, { models?: Record<string, unknown> }> }
    content.providers.codepuppy!.models = { m: { name: "m" } }
    const engine = await engineWith("platform-usable", { content: JSON.stringify(content), file: injection.config.file }, injection.models.file)
    expect(await settledIds(engine.get, "/api/provider")).toContain("codepuppy")
    const { requests } = await call(engine, "codepuppy")
    expect(requests.length).toBeGreaterThan(0)
    expect(requests[0]!.authorization).toBe(`Bearer ${PLATFORM_API_KEY_PLACEHOLDER}`)
  }, 60_000)
})
