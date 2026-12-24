import type { TargetPlatform } from "@codepuppy/kernel"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { existsSync, realpathSync } from "node:fs"
import { openPackagesStore, PackagesStoreError, type PackagesStore } from "./index"
import { projectBuiltinPolicy } from "../codepuppy-builtin-policy"
import { writeRuntimeSnapshot } from "./snapshot"
import { writeProjectPackageProjection } from "./projections"
import { syncExplicitConfig } from "../engine-explicit-config"
import { credentialStoreWritten, credentialsPublished } from "../../../../ext/host/main/sidecar-credentials"

let current: PackagesStore | undefined
let currentUserData: string | undefined
let degraded: PackagesStoreError | undefined
let initializationClose: Promise<void> | undefined
let reload: ((scope: "global" | { project: string }) => void) | undefined
/** Called after each commit has published its runtime snapshot (e.g. the computer-use host stops when its package goes). */
const committed = new Set<() => void>()
export function onPackagesCommitted(listener: () => void): () => void {
  committed.add(listener)
  return () => void committed.delete(listener)
}

/** `platform` is the host whose build the runtime snapshot names; this computer's when absent. */
export function initializePackagesStore(userDataPath: string, pluginDataHome: string, log: (line: string) => void, platform?: TargetPlatform) {
  if (current) return current
  degraded = undefined
  let store: PackagesStore | undefined
  try {
    store = openPackagesStore({ userDataPath, pluginDataHome,
      credentialPush: async () => { credentialStoreWritten(); await credentialsPublished() },
      runtimeSnapshot: db => { projectBuiltinPolicy(db, userDataPath); writeRuntimeSnapshot(db, userDataPath, pluginDataHome, platform) },
      engineProjection: () => {
        syncExplicitConfig()
        for (const listener of committed) listener()
      },
      projectProjection: (db, scopeKey, savedPath) => {
        const projectPath = savedPath ?? db.prepare("SELECT project_path FROM packages WHERE scope_key = ? UNION SELECT project_path FROM project_trust WHERE scope_key = ? LIMIT 1").get(scopeKey, scopeKey)?.project_path
        if (typeof projectPath !== "string" || realpathSync(projectPath) !== projectPath) throw new PackagesStoreError("scope-moved", "Installed project identity has moved")
        writeProjectPackageProjection(userDataPath, scopeKey, projectPath)
      },
      engineReload: scope => reload?.(scope), log,
    })
    store.recover()
    current = store
    currentUserData = userDataPath
    return store
  } catch (cause) {
    degraded = cause instanceof PackagesStoreError ? cause : new PackagesStoreError("integrity", cause instanceof Error ? cause.message : String(cause))
    initializationClose = store?.close().catch(error => log(`Extension initialization close failed: ${error instanceof Error ? error.message : String(error)}`))
    log(`扩展记录无法读取 (${degraded.code}): ${degraded.detail}`)
    throw degraded
  }
}

export function packagesStoreDegradedReason() { return degraded }

/** Empty before first install or during explicit degradation; existing truth requires recovery. */
export function packagesStoreForRead(userDataPath: string): PackagesStore | undefined {
  if (degraded) return
  if ((!current || currentUserData !== userDataPath) && !existsSync(layoutPaths(userDataPath).packagesDb)) return
  return packagesStore(userDataPath)
}

export function packagesStore(userDataPath?: string): PackagesStore {
  if (degraded) throw new PackagesStoreError(degraded.code, "扩展记录无法读取")
  if (!current || userDataPath !== undefined && userDataPath !== currentUserData) throw new PackagesStoreError("integrity", "扩展记录无法读取")
  return current
}

export function setPackagesReload(handler: (scope: "global" | { project: string }) => void) { reload = handler }

export async function closePackagesStore() {
  await current?.close()
  await initializationClose
  initializationClose = undefined
  degraded = undefined
  current = undefined
  currentUserData = undefined
  reload = undefined
}
