import { registerHooks } from "node:module"
import { realpathSync, statSync } from "node:fs"
import { basename, dirname, isAbsolute, join, relative, sep } from "node:path"
import { fileURLToPath } from "node:url"
import type { ExtensionRuntimeSnapshotV1 } from "../shared/extension-runtime-snapshot"
import { nativeSourceRoot } from "../shared/native-source-view"

/** Linking guard only: consented code retains its disclosed fs/process privileges. */
export function installRuntimePluginResolveGuard(snapshot: ExtensionRuntimeSnapshotV1) {
  const roots = [
    ...new Set(
      snapshot.packages.flatMap((pkg) =>
        pkg.entries.flatMap((item) => {
          const binding = item.hostCode
          if (!binding || !item.enabled || item.tripped) return []
          if (binding.materialization === "copy") return [modulePath(binding.runtimeRoot)]
          const target = modulePath(binding.sourceKey)
          const config = binding.policyResources.find(
            (resource) => isAbsolute(resource) && resource !== binding.sourceKey,
          )
          const configRoot = config ? modulePath(nativeSourceRoot(config)) : undefined
          return [
            configRoot && contains(configRoot, target)
              ? configRoot
              : statSync(target, { throwIfNoEntry: false })?.isDirectory()
                ? target
                : dirname(target),
          ]
        }),
      ),
    ),
  ]
  return registerHooks({
    resolve(specifier, context, nextResolve) {
      if (!context.parentURL?.startsWith("file:")) return nextResolve(specifier, context)
      const parent = modulePath(fileURLToPath(context.parentURL))
      const root = roots.find((root) => contains(root, parent))
      if (!root) return nextResolve(specifier, context)
      const resolved = nextResolve(specifier, context)
      if (
        resolved.url.startsWith("node:") ||
        specifier === "@opencode/plugin" ||
        specifier.startsWith("@opencode/plugin/")
      )
        return resolved
      if (resolved.url.startsWith("file:") && contains(root, modulePath(fileURLToPath(resolved.url)))) return resolved
      throw Object.assign(Error("Runtime plugin import escapes its source root"), {
        code: "ERR_CODEPUPPY_PLUGIN_IMPORT_ESCAPE",
      })
    },
  })
}

function contains(root: string, file: string) {
  const rel = relative(root, file)
  return rel === "" || (!isAbsolute(rel) && rel !== ".." && !rel.startsWith(".." + sep))
}

// Host.resolve uses a synthetic package.json parent and tries extensionless candidates before .mjs.
// Resolve its existing ancestors so missing names retain Node's native not-found/extension fallback.
function modulePath(file: string): string {
  try { return realpathSync(file) }
  catch (error) {
    if (!(error instanceof Error) || !("code" in error) || !["ENOENT", "ENOTDIR"].includes(String(error.code)) || dirname(file) === file) throw error
    return join(modulePath(dirname(file)), basename(file))
  }
}
