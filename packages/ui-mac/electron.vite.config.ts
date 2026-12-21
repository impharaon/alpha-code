import { sentryVitePlugin } from "@sentry/vite-plugin"
import { defineConfig } from "electron-vite"
import { APP_ENTRYPOINTS } from "./scripts/app-entrypoints"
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
    entrypoints: APP_ENTRYPOINTS.main,
    nodeEntrypoints: APP_ENTRYPOINTS.mainNode,
    outDirectory: "out/main",
    engine: { kind: "built-engine" },
  }),
  preload: {
    build: {
      rollupOptions: {
        input: APP_ENTRYPOINTS.preload,
        output: {
          format: "cjs",
          entryFileNames: "[name].js",
        },
      },
    },
  },
  renderer: {
    plugins: [...rendererPlugins(), sentry],
    root: APP_ENTRYPOINTS.rendererRoot,
    build: {
      sourcemap: true,
      rollupOptions: {
        input: APP_ENTRYPOINTS.renderer,
      },
    },
  },
})
