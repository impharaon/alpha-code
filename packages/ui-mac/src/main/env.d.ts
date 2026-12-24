// 引擎宿主的两个虚拟模块在 ext 里声明(host/ 与 engine/ 归它);旧端的 main 构建解析它们。
/// <reference path="../../../ext/host/virtual-modules.d.ts" />

interface ImportMetaEnv {
  readonly ALPHA_ENV: "prod" | "staging" | "dev"
  readonly OPENCODE_CHANNEL: string
  // #237:构建期 define 写入;缺失(源码直跑 / 无 git)为空串或 undefined,由读取端写「未知」。
  readonly CODEPUPPY_BUILD_COMMIT?: string
  readonly CODEPUPPY_BUILD_DATE?: string
  readonly CODEPUPPY_BUILD_ORIGIN?: string
  // #2000:随包引擎(内核)的版本,构建期 define 写入(scripts/build-identity.ts)。
  readonly CODEPUPPY_ENGINE_VERSION?: string
}

interface ImportMeta {
  readonly env: ImportMetaEnv
}
