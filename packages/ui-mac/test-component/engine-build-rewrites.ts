import { projectDirectoryAccessSource, sources } from "../../ext/engine/file-access-transform"
import { withEngineFiles } from "./engine-fenced-files"
import { packageManagerShellSource } from "../../ext/engine/package-manager-shell-transform"
import { PACKAGE_MANAGER_SCANNER, packageManagerScannerCode } from "../../ext/scripts/package-manager-build"

let installed = false

/**
 * The production engine build (packages/ext/scripts/build-engine.ts) rewrites Core/Plugin sources at its transform seam: the prepared-Shell
 * seam (H2), then the actual external-directory targets on FileAccess and its callers (R5). An engine loaded from source in a
 * test gets the same rewrites, in the same order, from the same two functions. The filter names only the files those two
 * functions rewrite (their `sources` lists), so a test's own transform of another Core file (v1-legacy-db.ts) still loads.
 * With the prepared-Shell seam the ext plans the package manager's commands, by the engine's own shell scanner (scripts/build.ts).
 * Call before the engine or ext modules are imported.
 */
export function installEngineBuildRewrites() {
  if (installed) return
  installed = true
  Bun.plugin({
    name: "engine-build-rewrites",
    setup(build) {
      build.module(PACKAGE_MANAGER_SCANNER, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
      const core = ["shell", "plugin/hooks", "plugin/host", ...sources].join("|")
      build.onLoad({ filter: new RegExp(`/packages/(?:core/src/(?:${core})|plugin/src/(?:effect/shell|promise/shell|promise/adapter))\\.ts$`) }, async (args) => {
        const code = withEngineFiles(await Bun.file(args.path).text())
        const delegated = packageManagerShellSource(code, args.path)
        return { contents: projectDirectoryAccessSource(delegated ?? code, args.path) ?? delegated ?? code, loader: "ts" }
      })
    },
  })
}
