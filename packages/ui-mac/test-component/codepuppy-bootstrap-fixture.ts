// 旧端主进程一侧的启动文档夹具;引擎与 ext 用的那一半在 packages/ext/test-fixtures/codepuppy-bootstrap.ts。
import { ENVIRONMENTS } from "@codepuppy/contracts-consumer"
import { configureUserDataPath } from "../../ext/host/main/user-data-path"
import { mkdirSync } from "node:fs"
import { configureEngineStoragePaths } from "../src/main/engine-paths"
import type { NormalizeEngineConfigDocument, EngineDocumentCheck } from "@opencode/core/config/codepuppy-document-shape"
import os from "node:os"
import path from "node:path"
import { buildCodePuppyBootstrap } from "../src/main/codepuppy-bootstrap-build"
import { codepuppyGlobalRoot } from "../../ext/host/main/engine-config-truth"
import {
  engineGlobalConfigDirectory,
  resolveEngineStoragePaths,
  standaloneOpenCodeConfigDirectory,
} from "../src/main/engine-paths"
import { __resetCodePuppyBootstrapForTests, publishCodePuppyBootstrap, type CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"

export * from "../../ext/test-fixtures/codepuppy-bootstrap"

/**
 * 按 main 的构建器(生产的 buildCodePuppyBootstrap)从「main 的环境」造一份文档并在本进程发布 —— 单进程测试里 process.env 同时
 * 扮演 main 的环境:用例照今天导出 CODEPUPPY_BASE_URL / CODEPUPPY_DEFAULT_MODEL / CODEPUPPY_WEBSEARCH_DISABLE
 * 与各个运维开关(CODEPUPPY_MODELS_DISABLE 等),再调这个,注入读到的就是 main 会交过去的那一份(各键的判法只在构建器里一处)。全局根缺省取 main 的
 * 解析(codepuppyGlobalRoot:快照 → 环境),引擎全局配置目录缺省按 main 的 engineGlobalConfigDirectory(测试隔离预载把 XDG 指向临时目录),
 * 其余路径落在全局根下。直接调注入的测试先调它,再把返回文档的 `paths.userConfig ?? null` 作为注入的第 4 个参数(sidecar 同一传法)。
 */
export function publishMainBootstrap(input: {
  userData: string
  globalRoot?: string
  userConfig?: string
  engineConfigDirectory?: string
  extPluginPath?: string
  /** boot 时出厂技能对账的结果(缺省:没有) */
  factorySkillDirs?: string[]
  env?: Record<string, string | undefined>
}): CodePuppyBootstrap {
  const env = input.env ?? process.env
  // 先撤掉上一份:全局根的解析会读已发布的文档
  __resetCodePuppyBootstrapForTests()
  const globalRoot = input.globalRoot ?? codepuppyGlobalRoot()
  const document = buildCodePuppyBootstrap({
    purpose: "interactive",
    endpointRoute: { environment: "prod", routeMode: "direct", preferred: ENVIRONMENTS.environments.prod!.direct },
    userDataPath: input.userData,
    globalRoot,
    userConfig: input.userConfig ?? path.join(globalRoot, "codepuppy.jsonc"),
    initialDirectory: globalRoot,
    databasePath: path.join(globalRoot, "test-engine.db"),
    engineConfigDirectory: input.engineConfigDirectory ?? engineGlobalConfigDirectory(input.userData),
    engineStorage: {
      ...resolveEngineStoragePaths({
        packaged: false,
        channel: "dev",
        env,
        home: os.homedir(),
        userDataPath: input.userData,
      }),
      database: path.join(globalRoot, "test-engine.db"),
      config: input.engineConfigDirectory ?? engineGlobalConfigDirectory(input.userData),
    },
    standaloneConfigDirectory: standaloneOpenCodeConfigDirectory(env, os.homedir()),
    extPluginPath: input.extPluginPath,
    officeMcpManifest: path.join(globalRoot, "test-office-mcp", "tools.json"),
    factorySkillDirs: input.factorySkillDirs ?? [],
    env,
    log: () => {},
    sidecarGeneration: 0,
  })
  publishCodePuppyBootstrap(document)
  return document
}

/** Keep Core's runtime imports after engineSandbox() freezes HOME/XDG, while using the actual checker. */
export const normalizeEngineConfigDocument: NormalizeEngineConfigDocument = (text) => {
  const checker = require(require.resolve("@opencode/core/config/codepuppy-document-check")) as {
    normalizeEngineConfigDocument: NormalizeEngineConfigDocument
  }
  return checker.normalizeEngineConfigDocument(text)
}
export function checkEngineConfigDocument(text: string): EngineDocumentCheck {
  return normalizeEngineConfigDocument(text).check
}

/** Test main hosts publish the same storage owner before invoking config consumers. */
export function configureMainEngineStorage(userData: string, config: string) {
  configureUserDataPath(userData)
  mkdirSync(path.join(userData, "state"), { recursive: true, mode: 0o700 })
  const paths = {
    ...resolveEngineStoragePaths({ packaged: false, channel: "dev", env: {}, home: userData, userDataPath: userData }),
    config,
  }
  configureEngineStoragePaths(paths)
  return paths
}
