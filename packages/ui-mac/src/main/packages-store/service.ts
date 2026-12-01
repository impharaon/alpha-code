import { realpathSync } from "node:fs"
import { openPackagesStore, PackagesStoreError, type PackagesStore } from "./index"
import { projectBuiltinPolicy } from "../codepuppy-builtin-policy"
import { writeRuntimeSnapshot } from "./snapshot"
import { writeProjectPackageProjection } from "./projections"
import { syncExplicitConfig } from "../engine-explicit-config"
import { credentialStoreWritten, credentialsPublished } from "../sidecar-credentials"

let current: PackagesStore | undefined
let currentUserData: string | undefined
let reload: ((scope: "global" | { project: string }) => void) | undefined

export function initializePackagesStore(userDataPath: string, pluginDataHome: string, log: (line: string) => void) {
  if (current) return current
  const store = openPackagesStore({ userDataPath, pluginDataHome,
    credentialPush: async () => { credentialStoreWritten(); await credentialsPublished() },
    runtimeSnapshot: db => { projectBuiltinPolicy(db, userDataPath); writeRuntimeSnapshot(db, userDataPath, pluginDataHome) },
    engineProjection: () => { syncExplicitConfig() },
    projectProjection: (db, scopeKey, savedPath) => {
      const projectPath = savedPath ?? db.prepare("SELECT project_path FROM packages WHERE scope_key = ? UNION SELECT project_path FROM project_trust WHERE scope_key = ? LIMIT 1").get(scopeKey, scopeKey)?.project_path
      if (typeof projectPath !== "string" || realpathSync(projectPath) !== projectPath) throw new PackagesStoreError("scope-moved", "Installed project identity has moved")
      writeProjectPackageProjection(userDataPath, scopeKey, projectPath)
    },
    engineReload: scope => reload?.(scope), log,
  })
  current = store
  currentUserData = userDataPath
  store.recover()
  return store
}

export function packagesStore(userDataPath?: string): PackagesStore {
  if (!current || userDataPath !== undefined && userDataPath !== currentUserData) throw new PackagesStoreError("integrity", "扩展记录无法读取")
  return current
}

export function setPackagesReload(handler: (scope: "global" | { project: string }) => void) { reload = handler }

export async function closePackagesStore() {
  await current?.close()
  current = undefined
  currentUserData = undefined
  reload = undefined
}
