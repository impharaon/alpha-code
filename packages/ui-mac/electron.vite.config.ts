import { sentryVitePlugin } from "@sentry/vite-plugin"
import { defineConfig } from "electron-vite"
import { createMainBuildContext, mainBuildForVite } from "./scripts/main-build-contract"
import { rendererPlugins } from "./scripts/renderer-vite"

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
    plugins: [...rendererPlugins(), sentry],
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
