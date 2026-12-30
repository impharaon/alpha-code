// `#1698`(DESIGN-upgrade-bootstrap-config §4.3、§10 R14):在测试进程里发布一份启动文档 —— sidecar 在 import 引擎、装 ext 之前做的
// 那一步。在起 ext / 引擎之前调用;同一进程里可以反复调用(先撤掉上一份)。夹具经生产解析器:形状错了在夹具这里就红。
import os from "node:os"
import path from "node:path"
import { publishProviderAllowList } from "../src/provider-allow"
import {
  CODEPUPPY_BOOTSTRAP_VERSION,
  __resetCodePuppyBootstrapForTests,
  parseCodePuppyBootstrap,
  publishCodePuppyBootstrap,
  type CodePuppyBootstrap,
} from "@opencode/util/codepuppy-bootstrap"

type Paths = CodePuppyBootstrap["paths"]

export type TestBootstrapInput = Partial<Paths> &
  Pick<Paths, "globalRoot"> & {
    registryChannel?: CodePuppyBootstrap["registryChannel"]
    platform?: {
      credentialRef?: string
      modelProxyBaseURL?: string
      defaultModelOverride?: string
      directModelProxyBaseURL?: string
      routeRef?: `{file:${string}}`
    }
    /** ADR-041 的 MCP 铸造路径(ADR-055 后休眠:main 不再写这个字段)。只给钉那条休眠路径的用例传。 */
    cloudMcp?: CodePuppyBootstrap["cloudMcp"]
    killSwitch?: boolean
    policyAccount?: string
    egressProxy?: string
    engine?: Partial<CodePuppyBootstrap["engine"]>
    factoryDirs?: string[]
    askTimeoutMs?: number
    switches?: Partial<CodePuppyBootstrap["switches"]>
    purpose?: CodePuppyBootstrap["purpose"]
    sidecarGeneration?: number
    documents?: CodePuppyBootstrap["documents"]
    modelTimeouts?: CodePuppyBootstrap["modelTimeouts"]
    launchers?: CodePuppyBootstrap["launchers"]
    memory?: CodePuppyBootstrap["memory"]
    ownConnectors?: CodePuppyBootstrap["ownConnectors"]
  }

/** 八个开关全关(没有任何运维导出时 main 写的那一份)。 */
export const NO_SWITCHES: CodePuppyBootstrap["switches"] = {
  modelsDisabled: false,
  identityDisabled: false,
  behaviorDisabled: false,
  promptRebrandDisabled: false,
  automationDisabled: false,
  readonlyDisabled: false,
  ecosystemInherit: false,
  extVerbose: false,
}

/** 开发构建放引擎数据的三个家目录(测试隔离预载把它们指向临时目录)。 */
function developmentStorage() {
  const own = (variable: string, ...otherwise: string[]) =>
    path.join(process.env[variable] || path.join(os.homedir(), ...otherwise), "codepuppy", "dev")
  const [dataHome, cacheHome, stateHome] = [own("XDG_DATA_HOME", ".local", "share"), own("XDG_CACHE_HOME", ".cache"), own("XDG_STATE_HOME", ".local", "state")]
  return {
    dataHome, cacheHome, stateHome,
    data: path.join(dataHome, "opencode"), cache: path.join(cacheHome, "opencode"), state: path.join(stateHome, "opencode"),
  }
}

/**
 * 只有 `globalRoot` 必填;其余缺省取全局根下面的路径(codepuppy.jsonc 在全局根下;Office 清单缺省指向一个不存在的文件 = 不给第一方
 * MCP 声明),平台凭据引用
 * 缺省指 userData 下的 CODEPUPPY_API_KEY 密钥文件(与 main 的 secretFileRef 同形),kill-switch 关,无云 MCP、无账户分区、无出网代理;
 * 引擎开关取桌面缺省(不拉 models.dev、文件监听开),没有出厂技能目录,审批期限缺省,八个开关全关。
 */
export function testBootstrap(input: TestBootstrapInput): CodePuppyBootstrap {
  const {
    purpose,
    registryChannel,
    platform,
    cloudMcp,
    killSwitch,
    policyAccount,
    egressProxy,
    engine,
    factoryDirs,
    askTimeoutMs,
    switches,
    sidecarGeneration,
    documents,
    modelTimeouts,
    launchers,
    memory,
    ownConnectors,
    ...paths
  } = input
  const userData = paths.userData ?? path.join(input.globalRoot, "test-userdata")
  return parseCodePuppyBootstrap({
    v: CODEPUPPY_BOOTSTRAP_VERSION,
    purpose: purpose ?? "interactive",
    paths: {
      userData,
      userConfig: path.join(input.globalRoot, "codepuppy.jsonc"),
      initialDirectory: input.globalRoot,
      database: ":memory:",
      engineConfigDirectory: path.join(input.globalRoot, "test-engine-config"),
      officeMcpManifest: path.join(input.globalRoot, "test-office-mcp", "tools.json"),
      ...paths,
      standaloneConfigDirectory:
        paths.standaloneConfigDirectory ??
        (process.env.OPENCODE_CONFIG_DIR || path.join(process.env.XDG_CONFIG_HOME || path.join(os.homedir(), ".config"), "opencode")),
      engineStorage: paths.engineStorage ?? {
        ...developmentStorage(),
        database: paths.database ?? ":memory:",
        config: paths.engineConfigDirectory ?? path.join(input.globalRoot, "test-engine-config"),
      },
    },
    ...(registryChannel ? { registryChannel } : {}),
    engine: { modelsFetch: false, filewatcher: true, ...engine },
    platform: { credentialRef: `{file:${path.join(userData, "codepuppy-secrets", "CODEPUPPY_API_KEY")}}`, ...platform },
    ...(cloudMcp ? { cloudMcp } : {}),
    webSearch: { killSwitch: killSwitch ?? false },
    skills: { factoryDirs: factoryDirs ?? [] },
    policy: policyAccount ? { account: policyAccount } : {},
    permission: askTimeoutMs === undefined ? {} : { askTimeoutMs },
    network: egressProxy ? { egressProxy } : {},
    switches: { ...NO_SWITCHES, ...switches },
    ...(sidecarGeneration === undefined ? {} : { sidecarGeneration }),
    ...(documents ? { documents } : {}),
    ...(modelTimeouts ? { modelTimeouts } : {}),
    ...(launchers ? { launchers } : {}),
    ...(memory ? { memory } : {}),
    ...(ownConnectors ? { ownConnectors } : {}),
  })
}

/** `#1889`:一份形状合法的本代启动器描述(路径只是绝对路径,不要求存在);需要真 Node 的用例自己传 `node`。 */
export function testLaunchers(root: string, node = "/app/l/node/bin/node"): NonNullable<CodePuppyBootstrap["launchers"]> {
  return {
    platform: "darwin-arm64", pinSet: "f".repeat(64), uv: "/app/l/uv/uv", uvx: "/app/l/uv/uvx", node,
    npmCli: "/app/l/node/lib/node_modules/npm/bin/npm-cli.js", npxCli: "/app/l/node/lib/node_modules/npm/bin/npx-cli.js",
    runtimeRoot: path.join(root, "connector-runtime"), pythonFileId: "python/darwin-arm64/3.12.16-20261124",
    packageManagerEnv: {}, environment: {}, firstPartyCacheRoots: {},
  }
}

/** 同 testBootstrap,并在本进程发布(先撤掉上一份)。 */
export function publishTestBootstrap(input: TestBootstrapInput): CodePuppyBootstrap {
  const document = testBootstrap(input)
  __resetCodePuppyBootstrapForTests()
  publishCodePuppyBootstrap(document)
  return document
}

/** 撤掉 sidecar 在本进程发布的两样:启动文档,与注入发布的供应商白名单(§10 R30)(afterEach / afterAll 用)。 */
export function unpublishTestBootstrap(): void {
  __resetCodePuppyBootstrapForTests()
  publishProviderAllowList(undefined)
}
