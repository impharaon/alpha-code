// `#1667`(#1662 L5,基线 §2.7 / 裁决书 F7、N1、N4、R13、R17):sidecar 交给 OpenCode 2 `start()` 的选项对象。
//
// H1 下上游 CLI 宿主(`packages/cli/src/server-process.ts:101-145`)不在路径上,它替 CLI 用户做的「环境变量 → 选项」映射
// 由 Code Puppy 自己做 —— 而且**只**做 Code Puppy 握着的那几项决定,每项都显式写值,不留给 OpenCode 的默认:
//   · 配置投影:`config.content`(注入,压在项目与全局之上)、`config.file`(当前环境的 codepuppy.jsonc)、
//     `config.directory`(全局配置目录,显式给出,不随继承来的 `OPENCODE_CONFIG_DIR` 漂);
//   · 数据目录:`database.path` 由 main 用与 db-safety 同一个推导算好传进来(engine-database-path.ts);
//   · 模型目录:`models.file`(治理过的目录快照)与 `models.fetch`(默认不拉 models.dev);
//   · 渠道:`app.channel` 恒为发布渠道,不随 Code Puppy 自己的 dev 构建变成 `dev`/`local` —— 那两个值会默认打开
//     引擎的实验开关(`packages/core/src/flag/resolve.ts` 的 `onByDefault`)。
//   · 出网 fetch:`fetch`(上游给嵌入方的接缝,引擎自己的模型 / 网页 / 远程 MCP 请求都经它)= keepalive-fetch.ts,
//     模型流读到 `[DONE]` 之后连接回池,不再每一步新开一条 TLS 连接。
//
// 本模块是纯函数(只用 util 的开关判法):测试断言**这个对象**(engine-server-options.test.ts),反向臂是「只把值设进环境变量」——
// 引擎核心不读 `OPENCODE_CONFIG_CONTENT` 一类变量,那条路在 H1 下静默失效。

import { exportedFlag } from "@opencode/util/codepuppy-bootstrap"
import { keepAliveFetch } from "./keepalive-fetch"

/** 上游 CLI 发布构建用的渠道名;不在 `local`/`dev` 里,实验开关默认关(`packages/core/src/flag/resolve.ts` 的 `onByDefault`)。 */
export const ENGINE_RELEASE_CHANNEL = "latest"

/** 模型请求头 `x-opencode-client` 的值(`packages/core/src/session/model-request.ts`);与 v1 时代 `OPENCODE_CLIENT=desktop` 同值。 */
export const ENGINE_CLIENT_NAME = "desktop"

/** renderer 的源(`oc://renderer`,windows.ts 的自定义协议);引擎按它放行 CORS。 */
export const ENGINE_CORS_ORIGINS = ["oc://renderer"] as const

export type EngineServerOptionsInput = {
  hostname: string
  port: number
  password: string
  /** 引擎包版本(`engine/engine-embed.ts` 的 `ENGINE_VERSION`)。 */
  engineVersion: string
  databasePath: string
  configDirectory: string
  config: { content: string; file?: string }
  models: { file?: string; fetch: false }
  filewatcher: boolean
  platform: NodeJS.Platform
}

export type EngineServerOptions = ReturnType<typeof buildEngineServerOptions>

export function buildEngineServerOptions(input: EngineServerOptionsInput) {
  return {
    app: { name: ENGINE_CLIENT_NAME, version: input.engineVersion, channel: ENGINE_RELEASE_CHANNEL },
    hostname: input.hostname,
    port: input.port,
    password: input.password,
    cors: [...ENGINE_CORS_ORIGINS],
    database: { path: input.databasePath },
    models: { ...(input.models.file ? { file: input.models.file } : {}), fetch: false as const },
    config: {
      directory: input.configDirectory,
      ...(input.config.file ? { file: input.config.file } : {}),
      content: input.config.content,
    },
    fs: { filewatcher: input.filewatcher, fff: input.platform !== "win32" },
    // 2.6.7 在没有 AGENTS.md 的目录改读 CLAUDE.md,也读 ~/.claude/CLAUDE.md;Code Puppy 只经导入门收这类文件,照旧不读。
    instructions: { claude: false },
    fetch: keepAliveFetch(),
  }
}

/**
 * 两个仍由用户 shell 导出可调的桌面默认:models.dev 远程拉取默认关(`OPENCODE_DISABLE_MODELS_FETCH` 没设 = 关拉取),文件监听默认开
 * (`OPENCODE_EXPERIMENTAL_FILEWATCHER` 没设 = 开)。H1 下引擎不读这两个名字,读它们的只有这里。按开关的唯一判法 exportedFlag 判
 * (空串就是没设)。`#1698`:main 的启动文档构建器每次 fork 调它一次(main 自己的环境),结果写进文档的 `engine`;sidecar 读文档。
 */
export function engineDesktopToggles(env: Record<string, string | undefined>) {
  return {
    modelsFetch: false as const,
    filewatcher: exportedFlag(env.OPENCODE_EXPERIMENTAL_FILEWATCHER) ?? true,
  }
}
