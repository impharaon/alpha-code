import { projectDirectoryAccessSource } from "../engine/file-access-transform"
import { packageManagerShellSource } from "../engine/package-manager-shell-transform"

let installed = false

/**
 * The production engine build (scripts/build-engine.ts) rewrites Core/Plugin sources at its transform seam: the prepared-Shell
 * seam (H2), then the actual external-directory targets on FileAccess and its callers (R5). An engine loaded from source in a
 * test gets the same rewrites, in the same order, from the same two functions; each one decides which files it rewrites.
 * Call before the engine or ext modules are imported.
 */
export function installEngineBuildRewrites() {
  if (installed) return
  installed = true
  Bun.plugin({
    name: "engine-build-rewrites",
    setup(build) {
      build.onLoad({ filter: /\/packages\/(?:core|plugin)\/src\/.+\.ts$/ }, async (args) => {
        const code = await Bun.file(args.path).text()
        const delegated = packageManagerShellSource(code, args.path)
        return { contents: projectDirectoryAccessSource(delegated ?? code, args.path) ?? delegated ?? code, loader: "ts" }
      })
    },
  })
}
