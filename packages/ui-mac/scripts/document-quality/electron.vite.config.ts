// Keep the production layout depth so resource paths resolve identically.
import { defineConfig } from "electron-vite"
import { createMainBuildContext, mainBuildForVite } from "../main-build-contract"

export default defineConfig({
  main: mainBuildForVite({
    context: createMainBuildContext(),
    entrypoints: {
      "document-quality-host": "scripts/document-quality/host.ts",
      sidecar: "../ext/host/main/sidecar.ts",
    },
    nodeEntrypoints: { "execution-file-worker": "../ext/host/main/execution-file-worker.ts" },
    outDirectory: "out/document-quality",
    engine: { kind: "built-engine" },
  }),
})
