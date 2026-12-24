import { projectDirectoryAccessSource } from "../../ext/engine/file-access-transform"
import { packageManagerShellSource } from "../../ext/engine/package-manager-shell-transform"

let installed = false

/**
 * The production engine build (packages/ext/scripts/build-engine.ts) rewrites Core/Plugin sources at its transform seam: the prepared-Shell
 * seam (H2), then the actual external-directory targets on FileAccess and its callers (R5). An engine loaded from source in a
 * test gets the same rewrites, in the same order, from the same two functions. The filter names only the files those two
 * functions rewrite (their `sources` lists), so a test's own transform of another Core file (v1-legacy-db.ts) still loads.
 * Call before the engine or ext modules are imported.
 */
export function installEngineBuildRewrites() {
  if (installed) return
  installed = true
  Bun.plugin({
    name: "engine-build-rewrites",
    setup(build) {
      build.onLoad({ filter: /\/packages\/(?:core\/src\/(?:shell|plugin\/hooks|plugin\/host|file-access|file-write|tool\/plugin\/(?:shell|patch|grep|glob|opencode|image-generate))|plugin\/src\/(?:effect\/shell|promise\/shell|promise\/adapter))\.ts$/ }, async (args) => {
        const code = await Bun.file(args.path).text()
        const delegated = packageManagerShellSource(code, args.path)
        return { contents: projectDirectoryAccessSource(delegated ?? code, args.path) ?? delegated ?? code, loader: "ts" }
      })
    },
  })
}
