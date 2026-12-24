// Freeze the engine's module-captured HOME/XDG before importing any Core-dependent test fixture.
import { resolveEngineStoragePaths } from "../src/main/engine-paths"
import { engineSandbox } from "../../ext/test-fixtures/engine-sandbox"
const sandbox = engineSandbox()
const storage = resolveEngineStoragePaths({ packaged: false, channel: "dev", env: process.env, home: sandbox.home, userDataPath: sandbox.root })
// Match sidecar.prepareSidecarEnv before either Global captures its module defaults.
Object.assign(process.env, { XDG_DATA_HOME: storage.dataHome, XDG_CACHE_HOME: storage.cacheHome, XDG_STATE_HOME: storage.stateHome })

import { readFileSync } from "node:fs"
import { sources } from "../../ext/engine/file-access-transform"
import { fencedFiles, useFencedFiles } from "./engine-fenced-files"
// Match the engine bundle's L1 alias before static imports capture the original file service. The bundle gives it to every engine
// module; since OpenCode 2.6.7 a Location borrows the host's one file service, so one module left on the original can hand it to all.
// Bun resolves tsconfig aliases before runtime onResolve, so the sources are rewritten as they load. The files other test plugins
// rewrite are theirs to load (engine-build-rewrites.ts, engine-execution-fence.ts, v1-legacy-db.ts).
useFencedFiles()
const elsewhere = ["shell", "plugin/hooks", "plugin/host", "pty", "database/v1-migration\\.bun", ...sources].join("|")
Bun.plugin({
  name: "engine-fenced-file-port",
  setup(build) {
    build.onLoad({ filter: new RegExp(`/packages/(?:core/src/(?!(?:${elsewhere})\\.ts$).*|server/src/.*|util/src/(?:bom|npm|effect-flock))\\.ts$`) }, (args) => ({
      contents: fencedFiles(readFileSync(args.path, "utf8")),
      loader: "ts",
    }))
  },
})
