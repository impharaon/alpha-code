import { layoutPaths } from "./user-data-layout"
import { desktopUserDataPath } from "./user-data-path"
// Closed official recipes and the runtime boundary their plaintext crosses.
import { createHash } from "node:crypto"
import { existsSync, readFileSync, realpathSync } from "node:fs"
import { userInfo, tmpdir } from "node:os"
import { isAbsolute, join, sep } from "node:path"
import { environmentFromMutableRoot } from "./codepuppy-environment"
import { keychainBackend } from "./codepuppy-keychain-backend"

// Source: DBHub v1.5.0 CLI migration template and https://dbhub.ai/config/toml .
export const DBHUB_READONLY_TOML =
  '[[sources]]\nid = "default"\ndsn = "${DSN}"\n\n[[tools]]\nname = "execute_sql"\nsource = "default"\nreadonly = true\n'
export { OFFICIAL_CONNECTOR_NAMES, isOfficialConnector, type OfficialConnectorName } from "./official-connector-names"
export const officialConnectorFailure = () =>
  new Error("official-connector-needs-reentry: secure storage or runtime prerequisite unavailable")
export const insideDirectory = (root: string, target: string) => target === root || target.startsWith(root + sep)

export function officialConnectorBackend() {
  const value = keychainBackend()
  // Only macOS currently supplies the process fence that keeps ciphertext/TOML/cwd outside
  // engine-write roots. chmod alone cannot provide that boundary on the other platforms.
  if (process.platform !== "darwin" || !value?.isEncryptionAvailable()) throw officialConnectorFailure()
  return value
}

/**
 * The runtime directory's path, purely computed (DESIGN-stored-credentials-fence §4.5, implementation amendment 2): the fence rule C1
 * and the credential table list this path whatever the availability check in officialRuntimeParent says at plan time — the plaintext
 * is written later, when the check is evaluated again.
 */
export function officialRuntimeParentPath(root: string) {
  return join(
    realpathSync.native(tmpdir()),
    `codepuppy-connectors-${process.getuid?.()}-${createHash("sha256").update(root).digest("hex").slice(0, 16)}`,
  )
}

/** The materialising path's check, then the same path: throws while the runtime directory must not be used. */
export function officialRuntimeParent(root: string) {
  const temp = realpathSync.native(tmpdir())
  if (
    insideDirectory(realpathSync.native(userInfo().homedir), temp) ||
    insideDirectory(realpathSync.native(process.cwd()), temp)
  )
    throw officialConnectorFailure()
  const base = environmentFromMutableRoot(root)
  if (!base) throw officialConnectorFailure()
  // Read the main-only workspace truth at this synchronous secret boundary. Importing the
  // tracker also imports renderer contract checks through tabs-preclean (Window.api order).
  const truthPath = layoutPaths(desktopUserDataPath()).workspaces
  if (existsSync(truthPath)) {
    const truth = JSON.parse(readFileSync(truthPath, "utf8"))
    if (
      truth.v !== 1 ||
      !Array.isArray(truth.workspaces) ||
      truth.workspaces.some(
        (path: unknown) =>
          typeof path !== "string" || !isAbsolute(path) || (existsSync(path) && insideDirectory(realpathSync.native(path), temp)),
      )
    )
      throw officialConnectorFailure()
  }
  return officialRuntimeParentPath(root)
}

