import { realpathSync, statSync } from "node:fs"
import { sha256Hex } from "@codepuppy/kernel"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { readRuntimeSnapshot } from "../shared/extension-runtime-snapshot-read"
import { layoutPaths } from "./user-data-layout"
import { desktopUserDataPath } from "./user-data-path"
import { EXTENSIONS_CONSENT_VERSION } from "./codepuppy-ext-trust"

/** Inode is a transient identity check while the native consent dialog is open. */
export type ProjectTrustIdentity = { directory: string; ino: string }
export type ProjectTrustEntry = { version: number; granted: boolean }

export function projectTrustIdentity(directory: string): ProjectTrustIdentity | undefined {
  try { return { directory: realpathSync(directory), ino: statSync(directory, { bigint: true }).ino.toString() } }
  catch { return undefined }
}

/** Main and sidecar read the same projection; the SQLite writer never enters this import graph. */
export function readProjectTrustEntry(identity: ProjectTrustIdentity, log: (line: string) => void = console.warn): ProjectTrustEntry | undefined {
  const bootstrap = tryCodePuppyBootstrap()
  const root = bootstrap?.paths.globalRoot ?? layoutPaths(desktopUserDataPath()).engine
  const snapshot = readRuntimeSnapshot(root)
  if (!snapshot) { log("Project trust snapshot is unavailable; no project is trusted"); return }
  const key = sha256Hex(new TextEncoder().encode(identity.directory))
  const entry = snapshot.projectTrust.find(entry => entry.scopeKey === key && entry.projectPath === identity.directory)
  return entry ? { version: EXTENSIONS_CONSENT_VERSION, granted: entry.decision === "trusted" } : undefined
}
