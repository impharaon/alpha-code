// Freeze the engine's module-captured HOME/XDG before importing any Core-dependent test fixture.
import { resolveEngineStoragePaths } from "../src/main/engine-paths"
import { engineSandbox } from "../../ext/test-fixtures/engine-sandbox"
const sandbox = engineSandbox()
const storage = resolveEngineStoragePaths({ packaged: false, channel: "dev", env: process.env, home: sandbox.home, userDataPath: sandbox.root })
// Match sidecar.prepareSidecarEnv before either Global captures its module defaults.
Object.assign(process.env, { XDG_DATA_HOME: storage.dataHome, XDG_CACHE_HOME: storage.cacheHome, XDG_STATE_HOME: storage.stateHome })

import { readFileSync } from "node:fs"
import { resolve } from "node:path"
// Match the engine bundle's L1 alias before static imports capture the original file service.
Bun.plugin({
  name: "engine-fenced-file-port",
  setup(build) {
    // Bun resolves tsconfig aliases before runtime onResolve; load the same L1 module at the Config consumers.
    build.onLoad({ filter: /\/packages\/core\/src\/config(?:\/.*)?\.ts$/ }, args => ({
      contents: readFileSync(args.path, "utf8").replaceAll('from "@opencode/util/fs-util"', `from ${JSON.stringify(resolve(import.meta.dir, "../../ext/engine/fenced-fs-util.ts"))}`),
      loader: "ts",
    }))

  },
})
