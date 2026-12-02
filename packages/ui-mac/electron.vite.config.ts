import { sentryVitePlugin } from "@sentry/vite-plugin"
import { defineConfig } from "electron-vite"
import appPlugin from "@opencode-ai/app/vite"
import { brandI18nPlugin } from "./scripts/brand-i18n"
import { createMainBuildContext, mainBuildForVite } from "./scripts/main-build-contract"
import { patchUpstreamPlugin } from "./scripts/patch-upstream"
import { UPSTREAM_LOGO_ALIAS } from "./scripts/upstream-logo-alias"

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
  main: mainBuildForVite({
    context: createMainBuildContext(),
    entrypoints: {
      index: "src/main/index.ts",
      sidecar: "src/main/sidecar.ts",
    },
    nodeEntrypoints: { "execution-file-worker": "src/main/execution-file-worker.ts" },
    outDirectory: "out/main",
    engine: { kind: "built-engine" },
  }),
  preload: {
    build: {
      rollupOptions: {
        input: { index: "src/preload/index.ts", recovery: "src/preload/recovery.ts", "mcp-app-shell": "src/preload/mcp-app-shell.ts" },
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
