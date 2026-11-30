import { sentryVitePlugin } from "@sentry/vite-plugin"
import { defineConfig } from "electron-vite"
import appPlugin from "@opencode-ai/app/vite"
import * as fs from "node:fs/promises"
import * as path from "node:path"
import { brandI18nPlugin } from "./scripts/brand-i18n"
import { buildIdentityDefine } from "./scripts/build-identity"
import { patchUpstreamPlugin } from "./scripts/patch-upstream"
import { UPSTREAM_LOGO_ALIAS } from "./scripts/upstream-logo-alias"
import { nodePtyPackage, resolveTargetArch } from "./scripts/target-arch"
import { packageManagerScannerPlugin } from "./scripts/package-manager-build"

// `#1667`(#1662 L5,清点表 H2):嵌进 sidecar 的 OpenCode 2 引擎包,由 prebuild 里的 scripts/build-engine.ts 用上游 Node 构建配置
// 产出(入口 engine/engine-embed.ts);原生资源在它旁边的 assets/,前导代码按 `import.meta.url` 找。
const ENGINE_DIST = "./dist-engine"

const alphaEnv = process.env.ALPHA_ENV
if (alphaEnv !== "prod" && alphaEnv !== "staging" && alphaEnv !== "dev") throw new Error("[environments] ALPHA_ENV must be prod, staging or dev")

const channel = (() => {
  const raw = process.env.OPENCODE_CHANNEL
  if (raw === "dev" || raw === "beta" || raw === "prod") return raw
  if (process.env.OPENCODE_CHANNEL === "latest") return "prod"
  return "dev"
})()

// #1496:按**目标**架构选 node-pty 包(`CODEPUPPY_TARGET_ARCH=arm64|x64`,缺省宿主架构)。包名会被编进
// out/main;这里也供 Windows 构建使用,保留 x64。mac 打包只接受 arm64(#1629),打包前由
// electron-builder.config.ts 的 beforePack 再核对一遍产物(scripts/target-arch.ts)。
const nodePtyPkg = nodePtyPackage(process.platform, resolveTargetArch())

const sentry =
  process.env.SENTRY_AUTH_TOKEN && process.env.SENTRY_ORG && process.env.SENTRY_PROJECT
    ? sentryVitePlugin({
        authToken: process.env.SENTRY_AUTH_TOKEN,
        org: process.env.SENTRY_ORG,
        project: process.env.SENTRY_PROJECT,
        telemetry: false,
        release: {
          name: process.env.SENTRY_RELEASE ?? process.env.VITE_SENTRY_RELEASE,
        },
        sourcemaps: {
          assets: "./out/renderer/**",
          filesToDeleteAfterUpload: "./out/renderer/**/*.map",
        },
      })
    : false

export default defineConfig({
  main: {
    resolve: { alias: [
      { find: /^@codepuppy\/kernel$/, replacement: path.resolve(import.meta.dirname, "../codepuppy-kernel/src/index.ts") },
      { find: "@codepuppy/kernel", replacement: path.resolve(import.meta.dirname, "../codepuppy-kernel/src") },
    ] },
    define: {
      "import.meta.env.OPENCODE_CHANNEL": JSON.stringify(channel),
      "import.meta.env.ALPHA_ENV": JSON.stringify(alphaEnv),
      // #237:提交 / 日期 / 来源(正式发布 or 本机构建)在构建期写入,账户浮层的「复制构建身份」读它们。
      ...buildIdentityDefine(channel, process.env, process.cwd()),
    },
    build: {
      rollupOptions: {
        // #367:ext-cas-gc-worker = CAS GC worker_threads 入口(调度器按 import.meta.url 同目录解析)。
        input: {
          index: "src/main/index.ts",
          sidecar: "src/main/sidecar.ts",
          "execution-file-worker": "src/main/execution-file-worker.ts",
          "ext-cas-gc-worker": "src/main/ext-cas-gc-worker.ts",
        },
        // Keep this identical to electron-vite's Node 20.11+ shim. Its regex insertion can
        // corrupt bundled TypeScript, while a Rollup banner places the shim safely.
        // (镜像上游 desktop 修复 f63a451b/#35270;2026-07-07 sync 后 ui-mac build 实锤同款损坏)
        // 引擎 chunk 的这四个名字也只由它提供:scripts/build-engine.ts 去掉了上游 banner 里同样的四句(#1662,两份并存 = 重复声明)。
        output: {
          banner: `
// -- CommonJS Shims --
import __cjs_mod__ from 'node:module';
const __filename = import.meta.filename;
const __dirname = import.meta.dirname;
const require = __cjs_mod__.createRequire(import.meta.url);
`,
        },
      },
      // `@codepuppy/contracts-consumer` is a private, source-only workspace package
      // (`exports: "./src/index.ts"`). If externalized it ships as raw .ts inside
      // app.asar/node_modules, where Node refuses to strip types at runtime
      // (ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING) and the main process crashes on
      // launch. Exclude it so rollup bundles+transpiles it (and its ajv deps) into the
      // main chunk. (`@codepuppy/ext` avoids this by shipping a built dist/plugin.js.)
      externalizeDeps: { include: [nodePtyPkg], exclude: ["@codepuppy/contracts-consumer", "@codepuppy/kernel"] },
    },
    plugins: [
      packageManagerScannerPlugin(),
      {
        name: "opencode:node-pty-narrower",
        enforce: "pre",
        resolveId(s) {
          if (s === "@lydell/node-pty") return nodePtyPkg
        },
      },
      {
        name: "opencode:virtual-server-module",
        enforce: "pre",
        resolveId(id) {
          if (id === "virtual:opencode-server") return this.resolve(`${ENGINE_DIST}/engine.mjs`)
        },
      },
      {
        // 引擎包被打进 out/main/chunks 的某个 chunk,它的 `import.meta.url` 随之落在 chunks/,所以 assets/ 跟着拷到那里。
        name: "opencode:copy-server-assets",
        async writeBundle(options) {
          await fs.cp(`${ENGINE_DIST}/assets`, path.join(options.dir!, "chunks", "assets"), { recursive: true })
        },
      },
    ],
  },
  preload: {
    build: {
      rollupOptions: {
        input: { index: "src/preload/index.ts", recovery: "src/preload/recovery.ts" },
        output: {
          format: "cjs",
          entryFileNames: "[name].js",
        },
      },
    },
  },
  renderer: {
    // brandI18nPlugin rewrites upstream app i18n brand strings at bundle time only —
    // the on-disk source stays untouched, so upstream sync never conflicts (ADR-005/006).
    // C14④:冻结(ADR-020)后补丁子串恒应命中,打偏=真漂移 → 默认 strict(build 即红);
    // 逃生 CODEPUPPY_PATCH_LENIENT=1(re-freeze 体检期临时放行)。
    plugins: [
      brandI18nPlugin({ strict: process.env.CODEPUPPY_PATCH_LENIENT !== "1" }),
      patchUpstreamPlugin({ strict: process.env.CODEPUPPY_PATCH_LENIENT !== "1" }),
      appPlugin,
      sentry,
    ],
    resolve: { alias: [UPSTREAM_LOGO_ALIAS] },
    publicDir: "../../../codepuppy-app/public",
    root: "src/renderer",
    build: {
      sourcemap: true,
      rollupOptions: {
        input: {
          main: "src/renderer/index.html",
          recovery: "src/renderer/recovery.html",
        },
      },
    },
  },
})
