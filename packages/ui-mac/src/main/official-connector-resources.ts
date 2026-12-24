import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import { renderPluginText, type EntryV2, type PackageTextBindings } from "@codepuppy/kernel"
import type { Staging } from "./packages-store"
import { packagesStore, packagesStoreForRead } from "./packages-store/service"
import { installedPackages } from "./packages-store/queries"
import { officialConnectorName } from "./official-connector-names"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { createHash, randomUUID } from "node:crypto"
import { constants, chmodSync, closeSync, existsSync, fstatSync, lstatSync, mkdirSync, openSync, readFileSync, readdirSync, realpathSync, rmSync } from "node:fs"
import { basename, dirname, isAbsolute, join, relative, sep } from "node:path"

import { environmentFromMutableRoot } from "../../../ext/host/main/codepuppy-environment"
import { credentialStoreWritten } from "../../../ext/host/main/sidecar-credentials"
import { DBHUB_READONLY_TOML, isOfficialConnector, officialConnectorBackend, officialConnectorFailure, officialRuntimeParent, type OfficialConnectorName } from "./official-connector-recipes"

const runs = new Map<string, { root: string; purpose: EnginePurpose; directory: string }>()
// Check every managed ancestor, never follow a planted link or adopt somebody else's directory.
function directory(path: string) {
  if (!existsSync(path)) mkdirSync(path, { mode: 0o700 })
  const stat = lstatSync(path)
  if (!stat.isDirectory() || stat.isSymbolicLink() || stat.uid !== process.getuid?.() || (stat.mode & 0o077) !== 0)
    throw officialConnectorFailure()
}
function managedDirectory(base: string, path: string) {
  const parent = realpathSync(base)
  const parts = relative(base, path).split(sep)
  if (parts.some((part) => !part || part === "..")) throw officialConnectorFailure()
  parts.reduce((current, part) => {
    const next = join(current, part)
    directory(next)
    return next
  }, parent)
}
function readProtected(file: string) {
  const fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW)
  try {
    const stat = fstatSync(fd)
    if (!stat.isFile() || stat.uid !== process.getuid?.() || (stat.mode & 0o077) !== 0 || stat.nlink !== 1)
      throw officialConnectorFailure()
    return readFileSync(fd)
  } finally {
    closeSync(fd)
  }
}
function writeProtected(file: string, bytes: string | Buffer, mode = 0o600) {
  writeLayerFile(file, bytes)
  chmodSync(file, mode)
}

export function officialConnectorPaths(root: string, name: string, version: string) {
  const base = environmentFromMutableRoot(root)
  if (!base || !isOfficialConnector(name) || !/^[a-zA-Z0-9][a-zA-Z0-9-]{0,95}$/.test(version))
    throw officialConnectorFailure()
  return {
    base: desktopUserDataPath(),
    secret: join(layoutPaths(desktopUserDataPath()).connectorSecrets, name, version),
    config: join(layoutPaths(desktopUserDataPath()).connectors, name, version),
  }
}

export function officialRuntimeRoot(root: string, purpose: EnginePurpose = "interactive") {
  const key = JSON.stringify([root, purpose])
  const existing = runs.get(key)?.directory
  if (existing) {
    directory(existing)
    return existing
  }
  sweepOfficialConnectorRuntime(root)
  const parent = officialRuntimeParent(root)
  managedDirectory(dirname(parent), parent)
  const run = join(parent, `${process.pid}-${randomUUID()}`)
  directory(run)
  runs.set(key, { root, purpose, directory: run })
  return run
}

/** The single main process owns this environment; retain only its current registered generation. */
export function sweepOfficialConnectorRuntime(root: string) {
  const parent = officialRuntimeParent(root)
  if (!existsSync(parent)) return
  directory(parent)
  for (const entry of readdirSync(parent)) {
    if (!/^\d+-[a-f0-9-]{36}$/.test(entry)) throw officialConnectorFailure()
    directory(join(parent, entry))
    if (![...runs.values()].some(run => run.root === root && run.directory === join(parent, entry))) rmSync(join(parent, entry), { recursive: true })
  }
}

export function clearOfficialConnectorRuntime(generation = [...runs.values()].map(run => run.directory)) {
  for (const [root, run] of runs) {
    if (!generation.includes(run.directory)) continue
    directory(run.directory)
    rmSync(run.directory, { recursive: true })
    runs.delete(root)
  }
}

/** Both application and child exit must settle even when a protected runtime root cannot be removed. */
export function clearOfficialConnectorRuntimeOnExit(generation?: string[]) {
  try {
    clearOfficialConnectorRuntime(generation)
  } catch {
    console.warn("official connector runtime cleanup failed on exit")
  }
}

export function assertOfficialConnectorSecret(name: OfficialConnectorName, value: string) {
  if (!value?.trim() || value !== value.trim() || /\{(?:file|env):|[\u0000\r\n]/.test(value))
    throw officialConnectorFailure()
  if (name === "github-official") return
  // v1.5.0 SQLiteDSNParser consumes a literal pathname. Require an existing local absolute
  // file; no remote dialect, relative cwd, memory DB, URL query or ambiguous encoded path.
  if (!value.startsWith("sqlite:///")) throw officialConnectorFailure()
  const file = value.slice("sqlite://".length)
  if (!isAbsolute(file) || /[?#%]/.test(file) || file.startsWith("//") || !lstatSync(file).isFile())
    throw officialConnectorFailure()
}

/**
 * `#1889`: what an official connector runs. GitHub is a fixed remote; DBHub runs its installed package's verified
 * `dbhub-readonly-v2` entry on this generation's bundled Node — never a PATH lookup, npx or the host's Node.
 */
export type OfficialConnectorCommandSource =
  | { name: "github-official" }
  | { name: "dbhub-readonly"; entry: Extract<EntryV2, { kind: "mcp"; transport: "stdio" }>; bindings: Pick<PackageTextBindings, "pluginRoot"> & { bundledNode: string } }

/** An earlier recipe revision, or a generation without bundled launchers, has no command: the official failure channel. */
export function officialConnectorCommandSource(name: OfficialConnectorName, entry: EntryV2, pluginRoot: string, bundledNode: string | undefined): OfficialConnectorCommandSource {
  if (name === "github-official") return { name }
  if (entry.kind !== "mcp" || entry.transport !== "stdio" || entry.officialRecipe !== "dbhub-readonly-v2" || !bundledNode) throw officialConnectorFailure()
  return { name, entry, bindings: { pluginRoot, bundledNode } }
}

/** The ephemeral plaintext file a definition references; restoring a credential needs no command. */
export function officialConnectorRuntimeFile(root: string, name: OfficialConnectorName, version: string, server: string, purpose: EnginePurpose = "interactive") {
  officialConnectorPaths(root, name, version)
  return join(officialRuntimeRoot(root, purpose), server, version, name === "github-official" ? "GITHUB_PERSONAL_ACCESS_TOKEN" : "DSN")
}

export function officialConnectorConfig(root: string, source: OfficialConnectorCommandSource, version: string, server: string, purpose: EnginePurpose = "interactive") {
  const paths = officialConnectorPaths(root, source.name, version)
  const file = officialConnectorRuntimeFile(root, source.name, version, server, purpose)
  const ref = `{file:${file}}`
  if (source.name === "github-official")
    return {
      file,
      config: {
        type: "remote" as const,
        url: "https://api.githubcopilot.com/mcp/",
        oauth: false as const,
        headers: { Authorization: `Bearer ${ref}`, "X-MCP-Toolsets": "repos", "X-MCP-Readonly": "true" },
      },
    }
  if (source.entry.officialRecipe !== "dbhub-readonly-v2") throw officialConnectorFailure()
  const { pluginRoot, bundledNode } = source.bindings
  const command = source.entry.command.map(text => renderPluginText(text, { pluginRoot, projectDir: pluginRoot, bundledNode }))
  return {
    file,
    config: {
      type: "local" as const,
      timeout: 60_000,
      command: [...command, "--config", join(paths.config, "dbhub.toml")],
      cwd: join(paths.config, "work"),
      environment: { DSN: ref },
    },
  }
}

export function prepareOfficialConnector(tx: Staging, root: string, name: OfficialConnectorName, value: string, server: string) {
  try {
    assertOfficialConnectorSecret(name, value)
    const encrypted = officialConnectorBackend().encryptString(value)
    const version = tx.txId
    const paths = officialConnectorPaths(root, name, version)
    tx.registerSecretDir(paths.secret)
    if (name === "dbhub-readonly") tx.registerSecretDir(paths.config)
    managedDirectory(paths.base, paths.secret)
    writeProtected(join(paths.secret, "secret.enc"), encrypted)
    if (name === "dbhub-readonly") {
      managedDirectory(paths.base, join(paths.config, "work"))
      writeProtected(join(paths.config, "dbhub.toml"), DBHUB_READONLY_TOML, 0o400)
      writeProtected(
        join(paths.secret, "recipe.json"),
        JSON.stringify({
          path: join(paths.config, "dbhub.toml"),
          sha256: createHash("sha256").update(DBHUB_READONLY_TOML).digest("hex"),
        }),
      )
    }
    restoreOfficialConnector(root, name, version, "disabled", server)
    return join(paths.secret, "secret.enc")
  } catch {
    throw officialConnectorFailure()
  }
}

export function restoreOfficialConnector(
  root: string,
  name: OfficialConnectorName,
  version: string,
  state: "enabled" | "disabled",
  server: string,
  purpose: EnginePurpose = "interactive",
) {
  try {
    const paths = officialConnectorPaths(root, name, version)
    managedDirectory(paths.base, paths.secret)
    const value = state === "enabled"
      ? officialConnectorBackend().decryptString(readProtected(join(paths.secret, "secret.enc")))
      : ""
    if (state === "enabled") assertOfficialConnectorSecret(name, value)
    const file = officialConnectorRuntimeFile(root, name, version, server, purpose)
    managedDirectory(officialRuntimeRoot(root, purpose), dirname(file))
    const written = !existsSync(file) || readProtected(file).toString() !== value
    if (written) {
      if (existsSync(file)) rmSync(file)
      writeProtected(file, value)
      // secrets 设计 v3.6 §4.3.2:写出的非空明文随整表推给当前这一代;停用的空串不推
      if (value) credentialStoreWritten()
    }
    // A disabled definition is never spawned; before its DSN is saved the template does not exist yet.
    // The engine still needs the complete leaf (an enabled-only leaf is dropped). Enabling re-checks it.
    if (name === "dbhub-readonly" && state === "enabled") {
      managedDirectory(paths.base, paths.config)
      directory(join(paths.config, "work"))
      if (
        readdirSync(join(paths.config, "work")).length ||
        readProtected(join(paths.config, "dbhub.toml")).toString() !== DBHUB_READONLY_TOML
      )
        throw officialConnectorFailure()
    }
    availability.set(bindingKey(root, name, version, purpose), state === "enabled")
    return { file, enabled: state === "enabled" }
  } catch {
    throw officialConnectorFailure()
  }
}

const availability = new Map<string, boolean>()
const bindingKey = (root: string, name: OfficialConnectorName, version: string, purpose: EnginePurpose = "interactive") => JSON.stringify([root, name, version, purpose])
let republished: Promise<boolean> = Promise.resolve(true)

export function readOfficialConnectorSecret(root: string, name: OfficialConnectorName, version: string) {
  const paths = officialConnectorPaths(root, name, version)
  managedDirectory(paths.base, paths.secret)
  return officialConnectorBackend().decryptString(readProtected(join(paths.secret, "secret.enc")))
}

export function officialConnectorGeneration(root: string, entry: EntryV2, secretRefs: Record<string, string>) {
  const name = officialConnectorName(entry)
  if (!name) return
  const prefix = join(layoutPaths(desktopUserDataPath()).connectorSecrets, name) + sep
  const file = Object.values(secretRefs).map(ref => ref.slice(6, -1)).find(file => file.startsWith(prefix) && basename(file) === "secret.enc")
  if (!file) return
  const version = basename(dirname(file))
  officialConnectorPaths(root, name, version)
  return { name, version }
}
export function officialConnectorAvailable(root: string, entry: EntryV2, secretRefs: Record<string, string>) {
  const generation = officialConnectorGeneration(root, entry, secretRefs)
  // A DBHub install from before the bundled recipe has no command to run (#1889): it stays unavailable until reinstalled.
  const runnable = entry.kind !== "mcp" || entry.officialRecipe !== "dbhub-readonly-v1"
  return !officialConnectorName(entry) || !!generation && runnable && availability.get(bindingKey(root, generation.name, generation.version)) === true
}

function publishAvailability() {
  republished = packagesStore().mutate("set-state", async () => {}, () => ({ value: true, afterCommit: [{ kind: "credential-push" }, { kind: "runtime-snapshot" }, { kind: "engine-projection" }] }))
    .catch(() => { console.warn("official connector availability projection failed"); return false })
}
export function officialAvailabilityPublished() { return republished }

export function settleOfficialConnectorCredential(server: string, intent: "enabled" | "disabled", scopeKey: string, purpose: EnginePurpose = "interactive") {
  const root = codepuppyGlobalRoot()
  const installed = installedPackages().find(pkg => pkg.scopeKey === scopeKey && pkg.entries.some(item => item.hostName === server && officialConnectorName(item.entry)))
  const item = installed?.entries.find(item => item.hostName === server)
  if (!installed || !item) return false
  const refs = packagesStore().read(db => Object.fromEntries(db.prepare("SELECT secret_id,credential_path FROM package_secrets WHERE pkg = ?").all(installed.pkg).map(row => [String(row.secret_id), `{file:${row.credential_path}}`])))
  const generation = officialConnectorGeneration(root, item.entry, refs)
  if (!generation) return false
  const prior = availability.get(bindingKey(root, generation.name, generation.version, purpose))
  try {
    restoreOfficialConnector(root, generation.name, generation.version, intent, server, purpose)
    if (prior !== (intent === "enabled")) publishAvailability()
    return true
  } catch {
    availability.set(bindingKey(root, generation.name, generation.version, purpose), false)
    if (prior !== false) publishAvailability()
    console.warn(`official-connector-needs-reentry: ${generation.name}`)
    return false
  }
}

/** Restore committed ciphertext before the next sidecar's credential publication and explicit image. */
export function restoreCommittedOfficialConnectors(purpose: EnginePurpose = "interactive") {
  if (!packagesStoreForRead(desktopUserDataPath())) return []
  const root = codepuppyGlobalRoot()
  try { sweepOfficialConnectorRuntime(root) } catch { console.warn("official connector orphan runtime cleanup failed") }
  for (const pkg of installedPackages()) for (const item of pkg.entries) {
    if (!officialConnectorName(item.entry)) continue
    const refs = packagesStore().read(db => Object.fromEntries(db.prepare("SELECT secret_id,credential_path FROM package_secrets WHERE pkg = ?").all(pkg.pkg).map(row => [String(row.secret_id), `{file:${row.credential_path}}`])))
    const generation = officialConnectorGeneration(root, item.entry, refs)
    if (!generation) continue
    try { restoreOfficialConnector(root, generation.name, generation.version, pkg.enabled && item.enabled ? "enabled" : "disabled", item.hostName, purpose) }
    catch {
      try { restoreOfficialConnector(root, generation.name, generation.version, "disabled", item.hostName, purpose) } catch { availability.set(bindingKey(root, generation.name, generation.version, purpose), false) }
      console.warn(`official-connector-needs-reentry: ${generation.name}`)
    }
  }
  publishAvailability()
  return [...runs.values()].filter(run => run.purpose === purpose).map(run => run.directory)
}
