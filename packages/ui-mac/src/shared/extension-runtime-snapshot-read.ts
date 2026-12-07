import { readFileSync, watch } from "node:fs"
import { dirname, join } from "node:path"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { pluginExecutableName, pluginRelativePath, validatePluginStructure } from "@codepuppy/kernel"
import type { ExtensionRuntimeSnapshotV1 } from "./extension-runtime-snapshot"
import { validMcpVersions } from "./package-install-metadata"

const snapshots = new Map<string, ExtensionRuntimeSnapshotV1>()

export function runtimeSnapshotPath(root: string) {
  const bootstrap = tryCodePuppyBootstrap()
  return bootstrap?.paths.globalRoot === root && bootstrap.paths.runtimeSnapshot ? bootstrap.paths.runtimeSnapshot : join(root, "runtime-snapshot.json")
}

/** The sidecar's only installation/trust input. Never imports the SQLite owner. */
export function readRuntimeSnapshot(root: string): ExtensionRuntimeSnapshotV1 | undefined {
  const file = runtimeSnapshotPath(root)
  try {
    const value: unknown = JSON.parse(readFileSync(file, "utf8"))
    if (!validSnapshot(value)) return
    const previous = snapshots.get(file)
    if (previous && value.revision <= previous.revision) return previous
    snapshots.set(file, value)
    return value
  } catch {
    return undefined
  }
}

/** Watch the directory so atomic rename keeps working; each consumer ignores stale revisions. */
export function watchRuntimeSnapshot(root: string, changed: () => void, log: (line: string) => void = console.warn) {
  const file = runtimeSnapshotPath(root)
  let revision = readRuntimeSnapshot(root)?.revision ?? -1
  try {
    const refresh = () => {
      const next = readRuntimeSnapshot(root)
      if (!next || next.revision <= revision) return
      revision = next.revision
      changed()
    }
    // Atomic replacements may be coalesced under the temporary filename. Revision is the filter.
    const watcher = watch(dirname(file), { persistent: false }, refresh)
    // Catch a commit between the initial read and the native subscription becoming active.
    const catchup = setImmediate(refresh)
    watcher.on("error", (cause) => log(`Package snapshot watcher stopped: ${cause.message}`))
    return () => { clearImmediate(catchup); watcher.close() }
  } catch (cause) {
    log(`Cannot watch package snapshot: ${cause instanceof Error ? cause.message : String(cause)}`)
    return () => {}
  }
}

function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
function validSnapshot(value: unknown): value is ExtensionRuntimeSnapshotV1 {
  if (!record(value) || value.v !== 1 || !Number.isSafeInteger(value.revision) || Number(value.revision) < 0 || !Array.isArray(value.packages) || !Array.isArray(value.projectTrust) || !Array.isArray(value.enabledSkillDirs)) return false
  if (!value.projectTrust.every((entry) => record(entry) && typeof entry.scopeKey === "string" && typeof entry.projectPath === "string" && ["trusted", "denied"].includes(String(entry.decision)))) return false
  if (!value.enabledSkillDirs.every((entry) => record(entry) && typeof entry.dir === "string" && (entry.scope === "global" || record(entry.scope) && typeof entry.scope.scopeKey === "string"))) return false
  return value.packages.every((pkg) => record(pkg) && typeof pkg.packageId === "string" && typeof pkg.name === "string" && typeof pkg.provider === "string" && typeof pkg.packageRoot === "string" && typeof pkg.pluginData === "string" && typeof pkg.manifestDigest === "string" && typeof pkg.hostCode === "boolean" &&
    (pkg.executables === undefined || record(pkg.executables) && Object.entries(pkg.executables).every(([name, path]) => pluginExecutableName(name) && pluginRelativePath(path))) &&
    (pkg.scope === "global" || record(pkg.scope) && typeof pkg.scope.scopeKey === "string" && typeof pkg.scope.projectPath === "string") &&
    Array.isArray(pkg.entries) && pkg.entries.every((item) => record(item) && validatePluginStructure(item.entry, "entry").valid && typeof item.enabled === "boolean" && typeof item.tripped === "boolean" && (item.hostName === undefined || typeof item.hostName === "string")) &&
    Array.isArray(pkg.secrets) && record(pkg.options) && record(pkg.secretRefs) && Object.values(pkg.secretRefs).every((ref) => typeof ref === "string" && /^\{file:[^}]+\}$/.test(ref)) && Array.isArray(pkg.grants) && pkg.grants.every((grant) => typeof grant === "string") &&
    (!pkg.hostCode || pkg.grants.includes("host-code")) && (pkg.mcpVersions === undefined || validMcpVersions(pkg.mcpVersions)) && (pkg.defaults === undefined || record(pkg.defaults) && (pkg.defaults.agent === undefined || typeof pkg.defaults.agent === "string")))
}
