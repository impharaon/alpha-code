import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"
// `#1667`(#1662 L5,基线 §2.7、清点表 D1 / E3,裁决书 F7 ARCH-NOTE ③):引擎读哪个会话库、哪个全局配置目录,由 Code Puppy
// 算、经 `start()` 的 `database.path` / `config.directory` 显式交给引擎 —— H1 下上游 CLI 宿主的推导
// (`packages/cli/src/database-path.ts`、`server-process.ts` 的 `OPENCODE_CONFIG_DIR`)不在路径上。
//
// 库在哪只算一次:数据目录与 `OPENCODE_DB` 覆盖规则就是 db-safety 的 `resolveDbPath`(DB 安全带预检读的同一个库),
// 这里不另写一份。差别只有一处是 Code Puppy 自己的决定:**非打包态**(dev / preview)不用正式库 `opencode.db`,
// 用 `opencode-<构建渠道>.db`(db-safety 的「dev 跑分支后缀库、守卫不适用」),免得开发构建碰到日用正式版的会话库。
import { join } from "node:path"
import { resolveDbPath } from "./db-safety"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import type { EngineStoragePaths } from "@opencode/util/codepuppy-bootstrap"
import { resolveAppEnvironment, type BuildChannel } from "../../../ext/host/main/codepuppy-environment"

/** `OPENCODE_DB=:memory:` 时 db-safety 不守(path=null),引擎也就用内存库。 */
const IN_MEMORY = ":memory:"

export function engineDatabasePath(input: {
  purpose?: EnginePurpose
  packaged: boolean
  env: Record<string, string | undefined>
  home: string
  /** Code Puppy 的构建渠道(dev / beta / prod),只决定非打包态的库文件名。 */
  channel: string
}): string {
  const env = input.packaged
    ? input.env
    : { ...input.env, OPENCODE_DB: input.env.OPENCODE_DB || `opencode-${input.channel.replace(/[^a-zA-Z0-9._-]/g, "-")}${input.purpose === "automation" ? "-automation" : ""}.db` }
  const file = resolveDbPath({ packaged: true, env, home: input.home }).path ?? IN_MEMORY
  if (input.purpose !== "automation" || file === IN_MEMORY || !input.packaged && !input.env.OPENCODE_DB) return file
  const extension = file.lastIndexOf(".") > file.lastIndexOf("/") ? file.lastIndexOf(".") : file.length
  return file.slice(0, extension) + ".automation" + file.slice(extension)
}

/** Preserved standalone source, used only by the one-time import and protection rules. */
export function standaloneOpenCodeConfigDirectory(env: Record<string, string | undefined>, home: string): string {
  return env.OPENCODE_CONFIG_DIR || join(env.XDG_CONFIG_HOME || join(home, ".config"), "opencode")
}

export function resolveEngineStoragePaths(input: { purpose?: EnginePurpose; packaged: boolean; channel: BuildChannel; env: Record<string, string | undefined>; home: string; userDataPath: string }): EngineStoragePaths {
  const environment = resolveAppEnvironment({ isPackaged: input.packaged, channel: input.channel })
  const dataHome = join(input.env.XDG_DATA_HOME || join(input.home, ".local", "share"), "codepuppy", environment)
  const cacheHome = join(input.env.XDG_CACHE_HOME || join(input.home, ".cache"), "codepuppy", environment)
  const stateHome = join(input.env.XDG_STATE_HOME || join(input.home, ".local", "state"), "codepuppy", environment)
  return {
    dataHome, cacheHome, stateHome,
    data: join(dataHome, "opencode"), cache: join(cacheHome, "opencode"), state: join(stateHome, "opencode"),
    database: engineDatabasePath({ ...input, env: { ...input.env, XDG_DATA_HOME: dataHome } }),
    config: engineGlobalConfigDirectory(input.userDataPath),
  }
}

export function engineGlobalConfigDirectory(userDataPath: string): string {
  return layoutPaths(userDataPath).engineGlobal
}

let mainStorage: Readonly<EngineStoragePaths> | undefined
/** Main publishes the resolved structure before any path consumer; sidecar consumes its immutable bootstrap. */
export function configureEngineStoragePaths(paths: EngineStoragePaths) {
  mainStorage = Object.freeze({ ...paths })
}
export function engineStoragePaths(): Readonly<EngineStoragePaths> {
  const paths = tryCodePuppyBootstrap()?.paths.engineStorage ?? mainStorage
  if (!paths) throw new Error("engine storage paths have not been initialized")
  return paths
}
