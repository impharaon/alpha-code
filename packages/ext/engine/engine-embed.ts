import { statSync } from "node:fs"
import { join, resolve } from "node:path"
// `#1667`(#1662 L5,基线 §2.4 H1 / 裁决书 R13、N1):嵌进 sidecar 的 OpenCode 2 引擎入口。
//
// 为什么不在 `src/` 下:它 import 上游引擎源码,放进 ui-mac 的类型检查程序会把整个引擎(含只在 bun 下成立的分支)拉进来。
// sidecar 看到的类型是 `src/main/env.d.ts` 里 `virtual:opencode-server` 的声明;本文件与上游 `start()` 选项的一致性由测试
// 用上游自己的 `ServerOptions` schema 解码判(engine-server-options.test.ts)。
//
// 构建:`scripts/build-engine.ts` 用上游自己的 Node 构建配置(`packages/cli/vite.node.config.ts` 的 `mainConfig`:同一套
// 插件、`node` 解析条件、node 前导代码与原生资源)把本文件打成 `dist-engine/engine.mjs`;electron-vite 把
// `virtual:opencode-server` 解析到那份产物(electron.vite.config.ts)。sidecar 只经那个虚拟模块 import 本文件,
// 而且在装好围栏、设好 `XDG_*` 与出网代理**之后**才 import(上游在模块装载时就按 `XDG_*` 算全局根目录,
// `@opencode/util/global-roots`)。测试在 bun 下直接 import 源码(sidecar-engine-host.test.ts)。
//
// 形状照抄上游 CLI 宿主(`packages/cli/src/server-process.ts` 的 `run`:同一层栈)与 L1a 实测过的接法
// (`docs/verification/2026-11-09-1662-l1/embed-entry.ts`),只留 Code Puppy 用到的那一半:
//   · `start()` + `Transform`:钩子拿到的是**监听端口的** dispatch app(同一张应用图,L1a E2),经
//     `HttpEffect.toWebHandler` 转成进程内 fetch。不取 `ServerFetch.make`(另一张图,R13)。
//   · **不传 `lifecycle`**(N1):传了会每次启动续跑未释放执行认领的会话,启动失败还会变成永久挂起。
//   · 选项对象由调用方构造(engine-server-options.ts),这里原样交给 `start()`,不读任何环境变量。
import { NodeServices } from "@effect/platform-node"
import { start, type Transform } from "@opencode/server/process"
import { codepuppyBootstrap, tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { CodePuppyProjectGate } from "@opencode/core/config/codepuppy-project-gate"
import { Database } from "@opencode/core/database/database"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Global } from "@opencode/util/global"
import { AppProcess } from "@opencode/util/process"
import { Effect, Exit, Layer, Scope } from "effect"
import type { NativeSourceSync } from "@opencode/schema/codepuppy-project-config"
import { HttpEffect, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http"
import { isClosedRoute } from "../host/shared/upstream-routes"
import { installPackageManagerEnvironment, type PackageManagerEnvironment } from "../host/shared/package-manager-environment"

declare const OPENCODE_VERSION: string | undefined

/** 引擎包的版本:构建期由上游 Node 构建配置的 `define` 写入;bun 直接跑源码(测试)时没有。 */
export const ENGINE_VERSION = typeof OPENCODE_VERSION === "string" ? OPENCODE_VERSION : "local"

export const projectConfigView = CodePuppyProjectGate.view

export type EngineServerOptions = Parameters<typeof start>[0]

/**
 * `#1698`(DESIGN-upgrade-bootstrap-config §4.2 第 4 步):用**本引擎 bundle 编进去的**解析器读一次 sidecar 已发布的启动文档;
 * 未发布、版本或形状与本 bundle 不符 ⇒ 抛 CodePuppyBootstrapError,sidecar 不起这台引擎。
 */
export function assertCodePuppyBootstrap(): void {
  codepuppyBootstrap()
}

export type EmbeddedEngine = {
  /** 监听地址,形如 `http://127.0.0.1:<port>`。 */
  readonly url: string
  /**
   * 监听端口那张应用图的 dispatch app(`Transform` 拿到的),转成 Web handler。**不带口令**:dispatch 对每个请求都验 Basic
   * (`packages/server/src/process.ts` 的 `dispatch`),补口令由调用方在外面包一层(I1)。
   */
  readonly dispatch: (request: Request) => Promise<Response>
  /** 关掉 `start()` 的作用域:上游的收尾(状态转 stopping、释放应用层、关监听)全在它的 finalizer 里。 */
  readonly close: () => Promise<void>
}

/** 上游默认打开、我们不用的接口(`upstream-routes.ts` 的 `closed`):监听端口与进程内 fetch 都答 404,与不存在的路径一样。 */
const withoutClosedRoutes: Transform = (app) =>
  Effect.flatMap(HttpServerRequest.HttpServerRequest, (request) =>
    isClosedRoute(request.url)
      ? Effect.succeed(HttpServerResponse.jsonUnsafe({ message: "Not found" }, { status: 404 }))
      : app,
  )

const layers = <A, E, R>(effect: Effect.Effect<A, E, R>) => {
  const paths = tryCodePuppyBootstrap()?.paths.engineStorage
  return effect.pipe(
    Effect.provide(LayerNode.compile(LayerNode.group([Global.node, AppProcess.node]), {
      replacements: paths ? [Global.node.replace(Global.layerWith({ data: paths.data, cache: paths.cache, state: paths.state, config: paths.config, log: join(paths.data, "log"), repos: join(paths.data, "repos"), bin: join(paths.cache, "bin") }))] : [],
    })),
    Effect.provide(NodeServices.layer),
  ) as Effect.Effect<A, E, Scope.Scope>
}

/** 第一次启动断在建表之前,留下的库文件最多这么大(只有打开 WAL 时写的那一页)。 */
const DATABASE_PAGE = 4096

/**
 * 新的库先在这里建好,再交给 `start()`(BR-04:独立 OpenCode 的 `auth.json` 不被导入)。OpenCode 2.6.7 起,引擎**新建**库文件时会把
 * 数据目录下的 `auth.json` 整份导进凭证表(`packages/core/src/database/migration.ts` 的 `apply`),没有开关;库里表已经在,就不再导入。
 * 建库时给引擎的数据目录是库文件自己:文件下面不会有别的文件,没有 `auth.json` 可读。已有的库不动,照旧由 `start()` 补迁移。
 */
const createDatabase = (name: string | undefined) =>
  Effect.gen(function* () {
    if (name === undefined || name === ":memory:") return
    const file = resolve((yield* Global.Service).data, name)
    if ((statSync(file, { throwIfNoEntry: false })?.size ?? 0) > DATABASE_PAGE) return
    yield* Layer.build(Database.layer({ path: file })).pipe(Effect.scoped, Effect.provideService(Global.Service, Global.make({ data: file })))
  })

/**
 * `onDispatch` 在 `Transform` 回调里**同步**调用(接口文档 I1 第 3 条):那一刻早于任何 Location 启动,也早于 ext 的 `setup`,
 * 调用方在这里发布进程内 fetch,ext 在 `setup` 里一定取得到。
 *
 * `#1713`(DESIGN-project-engine-config-takeover 契约 C):`projectTrust` 必填 —— 回答「用户是否对这个项目文件夹点过允许」,
 * 实现是 `#1709` 的同一个读法(host/main/engine-project-trust.ts)。在上游 `start()` 之前装进项目配置闸门;缺失就抛错,
 * sidecar 走既有的失败路径,不报 ready。
 *
 * 契约 C 增量(DESIGN-local-plugin-install v3.5 R-m,#1776 片 6a):`nativeSources` 可选 —— 闸门在每次配置装载(首次与每次 reload)
 * 结束前 await 它,取得原生文件来源绑定的开关状态;sidecar 的实现等 ext 预载完,经 hub bridge 的 `codepuppy.package.source` sync
 * 问 main。答不出 ⇒ undefined,闸门沿用上一代(首次装载按原生声明并记一行)。缺席 ⇒ 原生来源不作用。
 */
export async function startEngine(
  options: EngineServerOptions,
  hooks: {
    onDispatch?: (dispatch: EmbeddedEngine["dispatch"]) => void
    projectTrust: (directory: string) => boolean
    packageManagerEnvironment: PackageManagerEnvironment
    refreshPackageManagerEnvironment?: () => Promise<PackageManagerEnvironment>
    nativeSources?: NativeSourceSync
  },
): Promise<EmbeddedEngine> {
  if (typeof hooks?.projectTrust !== "function")
    throw new Error("startEngine: hooks.projectTrust is required — the project config gate cannot run without the trust reader (#1713)")
  CodePuppyProjectGate.install({ trusted: hooks.projectTrust, ...(hooks.nativeSources ? { nativeSources: hooks.nativeSources } : {}) })
  installPackageManagerEnvironment(hooks.packageManagerEnvironment, hooks.refreshPackageManagerEnvironment)
  const scope = Scope.makeUnsafe()
  let dispatch: EmbeddedEngine["dispatch"] | undefined
  try {
    const server = await Effect.runPromise(
      layers(
        createDatabase(options.database?.path).pipe(
          Effect.andThen(
            start(options, undefined, (served) => {
              const app = withoutClosedRoutes(served)
              dispatch = HttpEffect.toWebHandler(app)
              hooks.onDispatch?.(dispatch)
              return app
            }),
          ),
        ),
      ).pipe(Scope.provide(scope)),
    )
    if (!dispatch) throw new Error("OpenCode 2 start() never called the Transform hook — no in-process app")
    return {
      url: HttpServer.formatAddress(server.address),
      dispatch,
      close: () => Effect.runPromise(Scope.close(scope, Exit.void)),
    }
  } catch (error) {
    await Effect.runPromise(Scope.close(scope, Exit.void)).catch(() => undefined)
    throw error
  }
}

// Main consumes these pure functions through the same compiled Node boundary.
export { normalizeEngineConfigDocument, checkEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
