import { setNativePluginPackageState } from "./native-sources"
import {
  decodeConnectionRecordV1,
  withPackageBindingV1,
  type PackageConnectionReferenceV1,
} from "../../shared/package-codepuppy-connection"
import { isExtensionName } from "../../shared/extension-name"
import { officialConnectorName } from "../official-connector-names"
import { prepareOfficialConnector, readOfficialConnectorSecret } from "../official-connector-resources"
import {
  mergeInstallMetadata, readInstallMetadata,
  validPackageInstallMetadata,
  type PackageInstallMetadata,
} from "../../shared/package-install-metadata"
import { releaseConnectionBindings } from "../codepuppy-connection-store"
import {
  canonicalJson,
  decodePluginPackageV2,
  installedExecutables,
  installedPackageTree,
  sha256Hex,
  type PluginPackageV2,
  type Sha256,
  type TargetPlatform,
  type TreeNode,
} from "@codepuppy/kernel"
import { hostTargetPlatform } from "../platform"
import { mkdirSync, readFileSync, realpathSync } from "node:fs"
import { dirname, join } from "node:path"
import type { ExtensionRuntimeSnapshotV1 } from "../../shared/extension-runtime-snapshot"
import { writeLayerFile } from "../layer-file"
import { layoutPaths } from "../user-data-layout"
import { semverGt } from "../first-party-seed"
import {
  PackagesStoreError,
  type AfterCommit,
  type PackagesStore,
  type Reader,
  type Staging,
  type Writer,
} from "./index"
import { packageKey, pluginHostName, packageComponentId } from "./names"
import { materializePackageTree, recordPackageFiles, verifyPackageTree } from "./trees"

export type PackageScope = "global" | { project: string }
export type PackageOptions = ExtensionRuntimeSnapshotV1["packages"][number]["options"]
export type PackageInstall = {
  manifest: PluginPackageV2
  desiredState?: "enabled" | "disabled"
  connectionBindings?: readonly PackageConnectionReferenceV1[]
  installMetadata?: PackageInstallMetadata
  componentNames?: ReadonlyMap<string, string>
  componentStates?: ReadonlyMap<string, boolean>
  /** Marks the row as seed-preinstalled; once set, later updates keep it. */
  preinstalled?: boolean
  /** The host whose platform tree is installed; this host's when absent (§4.9 item 4). */
  platform?: TargetPlatform
  scope: PackageScope
  readFile(path: string): Promise<Uint8Array>
  linkRoot?: string
  options?: PackageOptions
  secrets?: ReadonlyMap<string, string>
  grants?: readonly string[]
  /** S17's main-side prepare supplies the runtime tree and policy resources, never the manifest. */
  nativeSource?: { file: string; entry: string; target: string }
  expectedGeneration?: number
  /**
   * Runs inside the serialized commit transaction against the live row; its componentStates replace `componentStates`
   * (computed from state no concurrent write can change). Throwing rolls the commit back.
   */
  commitGuard?: (db: Writer, previous: Record<string, unknown> | undefined) => { componentStates: ReadonlyMap<string, boolean> }
  prepareHostCode?: (tx: Staging) => Promise<NonNullable<PackageInstall["hostCode"]>>
  hostCode?: {
    sourceKey: string
    policyResources: ReadonlyMap<string, readonly string[]>
    runtime?: { tree: readonly TreeNode[]; readFile(path: string): Promise<Uint8Array> }
  }
}

export function packageScope(scope: PackageScope) {
  if (scope === "global") return { scope: "global" as const, scopeKey: "", projectPath: null }
  const projectPath = realpathSync(scope.project)
  return { scope: "project" as const, scopeKey: sha256Hex(new TextEncoder().encode(projectPath)), projectPath }
}

export function packageAfterCommit(scope: ReturnType<typeof packageScope>): AfterCommit[] {
  return [
    { kind: "credential-push" },
    { kind: "runtime-snapshot" },
    { kind: "engine-projection" },
    ...(scope.scope === "project" ? [{ kind: "project-projection" as const, scopeKey: scope.scopeKey }] : []),
    { kind: "engine-reload", scope: scope.projectPath ? { project: scope.projectPath } : "global" },
    { kind: "gc" },
  ]
}

/** One package revision, all its owners/config/credentials/consent, and its journal commit together. */
export function installPackage(store: PackagesStore, userDataPath: string, input: PackageInstall) {
  const decoded = decodePluginPackageV2(input.manifest)
  if (!decoded.ok)
    return Promise.reject(
      new PackagesStoreError("integrity", decoded.errors.map((error) => `${error.path}: ${error.detail}`).join("; ")),
    )
  const manifest = decoded.value
  if (input.installMetadata !== undefined && !validPackageInstallMetadata(input.installMetadata))
    return Promise.reject(new PackagesStoreError("integrity", "Invalid package installation metadata"))
  const platform = "platform" in input ? input.platform : hostTargetPlatform()
  const installedTree = manifest.materialization === "copy" ? installedPackageTree(manifest, platform) : undefined
  if (manifest.materialization === "copy" && !installedTree)
    return Promise.reject(new PackagesStoreError("integrity", "Package has no build for this computer"))
  const scope = packageScope(input.scope)
  const old = store.read((db) => installedRow(db, manifest.id, scope))
  return store.mutate(
    old ? "update" : "install",
    async (tx) => {
      const hostCode = input.prepareHostCode ? await input.prepareHostCode(tx) : input.hostCode
      const tree =
        manifest.materialization === "copy"
          ? await materializePackageTree({
              tx,
              userDataPath,
              kind: "packages",
              tree: installedTree!,
              readFile: input.readFile,
            })
          : undefined
      const linkRoot =
        manifest.materialization === "link" ? realpathSync(input.linkRoot ?? manifest.source.locator) : null
      const runtime = hostCode?.runtime
        ? await materializePackageTree({ tx, userDataPath, kind: "runtime", ...hostCode.runtime })
        : undefined
      if (
        (hostCode || input.grants?.includes("host-code")) &&
        (!hostCode?.sourceKey || (manifest.materialization === "copy" && !runtime))
      )
        throw new PackagesStoreError(
          "integrity",
          "Host-code installation requires its prepared source and runtime binding",
        )
      const current = store.read((db) => installedRow(db, manifest.id, scope))
      const options =
        input.options ??
        Object.fromEntries(
          Object.entries(current ? store.read((db) => packageOptions(db, Number(current.pkg))) : {}).filter(
            ([key]) => !!manifest.options?.[key],
          ),
        )
      validatePackageOptions(manifest, options)
      const names = store.read((db) => {
        const occupied = new Set<string>()
        const previous = current
          ? db.prepare("SELECT entry_id, kind, name FROM components WHERE pkg = ?").all(current.pkg!)
          : []
        return new Map(
          manifest.entries.map((entry) => {
            const old = previous.find((component) => component.entry_id === entry.id && component.kind === entry.kind)
            return [
              entry.id,
              input.componentNames?.get(entry.id) ??
                (old
                  ? String(old.name)
                  : pluginHostName(
                      entry,
                      manifest.id,
                      occupied,
                      (name) =>
                        !db
                          .prepare(
                            "SELECT 1 FROM components WHERE scope = ? AND scope_key = ? AND kind = ? AND name = ? AND pkg <> ?",
                          )
                          .get(scope.scope, scope.scopeKey, entry.kind, name, current?.pkg ?? -1),
                    )),
            ]
          }),
        )
      })
      const secrets = preparePackageSecrets(
        store,
        userDataPath,
        tx,
        manifest,
        scope,
        options,
        input.secrets,
        current ? Number(current.pkg) : undefined,
        names,
      )
      return {
        tree,
        runtime,
        linkRoot,
        options,
        secrets,
        names,
        hostCode,
        // DESIGN-v033-plugins-preview-office §4.7 / R10: merged key by key (upgrades come through here too).
        metadata: mergeInstallMetadata(readInstallMetadata(current?.install_metadata_json), input.installMetadata),
      }
    },
    (db, prepared) => {
      verifyScope(scope)
      const previous = installedRow(db, manifest.id, scope)
      if (input.expectedGeneration !== undefined && Number(previous?.generation ?? 0) !== input.expectedGeneration)
        throw new PackagesStoreError("integrity", "revision-changed")
      const guarded = input.commitGuard?.(db, previous)
      const componentStates = guarded?.componentStates ?? input.componentStates
      const manifestDigest: Sha256 = `sha256:${sha256Hex(new TextEncoder().encode(canonicalJson(manifest)))}`
      const at = new Date().toISOString()
      const row = db
        .prepare(
          `INSERT INTO packages (package_id,scope,scope_key,project_path,manifest_json,manifest_digest,materialization,content_digest,link_root,generation,previous_digest,desired_state,installed_at,updated_at,source_key,install_metadata_json,preinstalled)
      VALUES (?,?,?,?,?,?,?,?,?,1,NULL,'enabled',?,?,?,?,?) ON CONFLICT (package_id,scope,scope_key) DO UPDATE SET
      manifest_json=excluded.manifest_json, manifest_digest=excluded.manifest_digest, materialization=excluded.materialization,
      content_digest=excluded.content_digest,link_root=excluded.link_root,generation=packages.generation+1,previous_digest=packages.manifest_digest,updated_at=excluded.updated_at,source_key=excluded.source_key,install_metadata_json=excluded.install_metadata_json,preinstalled=max(packages.preinstalled,excluded.preinstalled) RETURNING pkg`,
        )
        .get(
          manifest.id,
          scope.scope,
          scope.scopeKey,
          scope.projectPath,
          canonicalJson(manifest),
          manifestDigest,
          manifest.materialization,
          prepared.tree?.digest ?? null,
          prepared.linkRoot,
          at,
          at,
          manifest.risk.hostCode ? (prepared.hostCode?.sourceKey ?? null) : null,
          canonicalJson(prepared.metadata),
          input.preinstalled ? 1 : 0,
        )!
      const pkg = Number(row.pkg)
      // A present global row supersedes the user's earlier removal of a preinstalled package.
      if (scope.scope === "global") db.prepare("DELETE FROM preinstalled_tombstones WHERE package_id = ?").run(manifest.id)
      if (input.nativeSource)
        db.prepare(
          "UPDATE native_source_bindings SET desired_state = 'enabled', removed = 0, updated_at = ? WHERE scope_key = ? AND file = ? AND kind = 'plugin' AND entry = ? AND target = ?",
        ).run(at, scope.scopeKey, input.nativeSource.file, input.nativeSource.entry, input.nativeSource.target)
      if (input.desiredState)
        db.prepare("UPDATE packages SET desired_state = ? WHERE pkg = ?").run(input.desiredState, pkg)
      for (const binding of input.connectionBindings ?? []) {
        const stored = db
          .prepare("SELECT record_json FROM connections WHERE connection_id = ?")
          .get(binding.connectionId)
        const decoded = stored && decodeConnectionRecordV1(JSON.parse(String(stored.record_json)))
        if (!decoded || !decoded.ok)
          throw new PackagesStoreError("integrity", "Package connection is no longer available")
        db.prepare("UPDATE connections SET record_json = ? WHERE connection_id = ?").run(
          canonicalJson(withPackageBindingV1(decoded.record, binding.componentId, "bind", at)),
          binding.connectionId,
        )
      }
      // Host-code consent survives same-source updates; every other grant remains digest-bound.
      db.prepare(
        "DELETE FROM grants WHERE pkg = ? AND ((capability <> 'host-code' AND manifest_digest <> ?) OR (capability = 'host-code' AND (source_key <> ? OR ? = 0)))",
      ).run(pkg, manifestDigest, prepared.hostCode?.sourceKey ?? "", manifest.risk.hostCode ? 1 : 0)
      if (previous && manifest.risk.hostCode)
        db.prepare(
          "UPDATE grants SET manifest_digest = ? WHERE pkg = ? AND capability = 'host-code' AND source_key = ?",
        ).run(manifestDigest, pkg, prepared.hostCode?.sourceKey ?? "")
      for (const capability of input.grants ?? [])
        db.prepare("INSERT OR REPLACE INTO grants VALUES (?,?,?,?,?)").run(
          pkg,
          capability,
          at,
          manifestDigest,
          capability === "host-code" ? (prepared.hostCode?.sourceKey ?? null) : null,
        )
      const nativeAdmitted =
        db
          .prepare(
            "SELECT 1 FROM grants WHERE pkg = ? AND capability = 'host-code' AND manifest_digest = ? AND source_key = ?",
          )
          .get(pkg, manifestDigest, prepared.hostCode?.sourceKey ?? null) !== undefined
      const states = new Map(
        db
          .prepare(
            "SELECT entry_id, kind, name, enabled, crash_count, tripped_at, trip_reason FROM components WHERE pkg = ?",
          )
          .all(pkg)
          .map((row) => [row.entry_id, row]),
      )
      db.prepare("DELETE FROM components WHERE pkg = ?").run(pkg)
      const occupied = new Set<string>()
      for (const entry of manifest.entries) {
        const name = prepared.names.get(entry.id)!
        if (!isExtensionName(name)) throw new PackagesStoreError("integrity", "Invalid installed component name")
        const previousState = states.get(entry.id)
        const state = previousState?.kind === entry.kind ? previousState : undefined
        const resources = prepared.hostCode?.policyResources.get(entry.id)
        if (entry.kind === "opencode-plugin" && nativeAdmitted && !resources)
          throw new PackagesStoreError("integrity", `Missing policy resources for ${entry.id}`)
        // A native connector's digest covers the binaries its command runs, so a binary-only update changes it.
        const binaries = new Set(
          manifest.materialization === "copy" && entry.kind === "mcp" && entry.transport === "stdio"
            ? entry.command.flatMap((item) => item.flatMap((part) => typeof part !== "string" && "executable" in part ? [installedExecutables(manifest, platform)[part.executable]] : []))
            : [],
        )
        const nodes =
          manifest.materialization === "copy"
            ? installedTree!.filter(
                (node) =>
                  node.path === entry.sourcePath ||
                  (entry.kind === "skill" && node.path.startsWith(entry.directory + "/")) ||
                  binaries.has(node.path),
              )
            : manifest.link.topLevel
        const digest = `sha256:${sha256Hex(new TextEncoder().encode(canonicalJson({ entry, nodes })))}`
        db.prepare(
          "INSERT INTO components (pkg,scope,scope_key,kind,name,entry_id,component_digest,enabled,runtime_digest,policy_resources_json,crash_count,tripped_at,trip_reason) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
        ).run(
          pkg,
          scope.scope,
          scope.scopeKey,
          entry.kind,
          name,
          entry.id,
          digest,
          entry.kind === "opencode-plugin" && !nativeAdmitted
            ? 0
            : componentStates?.has(entry.id)
              ? Number(componentStates.get(entry.id))
              : (state?.enabled ?? 1),
          entry.kind === "opencode-plugin" ? (prepared.runtime?.digest ?? null) : null,
          entry.kind === "opencode-plugin" ? canonicalJson(resources ?? []) : null,
          state?.crash_count ?? 0,
          state?.tripped_at ?? null,
          state?.trip_reason ?? null,
        )
      }
      if (prepared.tree) recordPackageFiles(db, prepared.tree.digest, prepared.tree.tree)
      if (prepared.runtime) recordPackageFiles(db, prepared.runtime.digest, prepared.runtime.tree)
      db.prepare("DELETE FROM package_options WHERE pkg = ?").run(pkg)
      for (const [key, value] of Object.entries(prepared.options))
        db.prepare("INSERT INTO package_options VALUES (?,?,?)").run(pkg, key, canonicalJson(value))
      db.prepare("DELETE FROM package_secrets WHERE pkg = ?").run(pkg)
      for (const secret of prepared.secrets)
        db.prepare("INSERT INTO package_secrets VALUES (?,?,?,?)").run(pkg, secret.id, secret.path, secret.txId)
      return { value: { packageId: manifest.id, manifestDigest, pkg }, afterCommit: packageAfterCommit(scope) }
    },
  )
}

/** Every install and update path names components by their exact source names, never hashed host names (§4.4 item 2). */
export function exactComponentNames(manifest: PluginPackageV2): ReadonlyMap<string, string> {
  return new Map(manifest.entries.map((entry) => [entry.id, entry.sourceName]))
}

/**
 * Nothing is left for the user to supply: no host code, every secret provided or already stored,
 * and no required MCP login. The ledger keeps no OAuth grant, so a required login is never ready here.
 */
export function isPackageReadyToEnable(
  manifest: PluginPackageV2,
  providedSecrets?: ReadonlyMap<string, string>,
  storedSecretIds: ReadonlySet<string> = new Set(),
) {
  return (
    !manifest.risk.hostCode &&
    manifest.secrets.every((need) => !!providedSecrets?.get(need.id) || storedSecretIds.has(need.id)) &&
    !manifest.entries.some(
      (entry) => entry.kind === "mcp" && entry.transport !== "stdio" && !!entry.oauth && entry.oauth.required,
    )
  )
}

export type PackageUpgrade = Pick<PackageInstall, "manifest" | "scope" | "readFile" | "secrets" | "grants" | "preinstalled" | "installMetadata" | "platform"> & {
  /** Commit only over an installed version this one is strictly newer than; otherwise a clean no-op (`skipped: "not-newer"`). */
  requireNewerVersion?: boolean
}

/**
 * Updates an installed package through installPackage, keeping the package switch and every existing
 * component switch. A component new in this version follows an enabled package when nothing is missing.
 * The installed row, its switches and its stored secrets are read inside the serialized commit transaction,
 * so a concurrent component toggle or a newer upgrade committed meanwhile is never overwritten.
 */
export async function upgradePreservingPreferences(store: PackagesStore, userDataPath: string, candidate: PackageUpgrade) {
  const decoded = decodePluginPackageV2(candidate.manifest)
  if (!decoded.ok)
    throw new PackagesStoreError("integrity", decoded.errors.map((error) => `${error.path}: ${error.detail}`).join("; "))
  const manifest = decoded.value
  const scope = packageScope(candidate.scope)
  if (!store.read((db) => installedRow(db, manifest.id, scope))) throw new PackagesStoreError("integrity", "Package is not installed")
  const { requireNewerVersion, ...install } = candidate
  // No desiredState: the conflict update keeps the user's package switch.
  const committed = installPackage(store, userDataPath, {
    ...install,
    manifest,
    componentNames: exactComponentNames(manifest),
    commitGuard: (db, row) => {
      if (!row) throw new PackagesStoreError("integrity", "Package is not installed")
      const installedVersion = (JSON.parse(String(row.manifest_json)) as PluginPackageV2).version ?? ""
      if (requireNewerVersion && !semverGt(manifest.version ?? "", installedVersion)) throw new PackagesStoreError("integrity", NOT_NEWER)
      const components = new Map(
        db.prepare("SELECT entry_id, kind, enabled FROM components WHERE pkg = ?").all(row.pkg as number)
          .map((component) => [String(component.entry_id), { kind: String(component.kind), enabled: component.enabled === 1 }]),
      )
      const secretIds = new Set(db.prepare("SELECT secret_id FROM package_secrets WHERE pkg = ?").all(row.pkg as number).map((secret) => String(secret.secret_id)))
      const added = row.desired_state === "enabled" && isPackageReadyToEnable(manifest, candidate.secrets, secretIds)
      return {
        componentStates: new Map(manifest.entries.map((entry) => {
          const old = components.get(entry.id)
          return [entry.id, old?.kind === entry.kind ? old.enabled : added] as const
        })),
      }
    },
  })
  try {
    return { ...(await committed), skipped: undefined }
  } catch (error) {
    // A newer version committed while this one was being prepared: nothing was written.
    if (error instanceof PackagesStoreError && error.detail === NOT_NEWER) return { packageId: manifest.id, manifestDigest: undefined, pkg: undefined, skipped: "not-newer" as const }
    throw error
  }
}
const NOT_NEWER = "installed version is not older than this candidate"

/** Reconciliation reads this before reinstalling a preinstalled package the user removed. */
export function hasPreinstalledTombstone(db: Reader | Writer, packageId: string) {
  return db.prepare("SELECT 1 FROM preinstalled_tombstones WHERE package_id = ?").get(packageId) !== undefined
}

/**
 * `isSeedPreinstalled` is the caller's seed-membership fact; a global removal of a preinstalled
 * package records its tombstone in the same commit so startup reconciliation never reinstalls it.
 */
export function uninstallPackage(store: PackagesStore, packageId: string, scopeInput: PackageScope, isSeedPreinstalled?: boolean) {
  const scope = packageScope(scopeInput)
  return store.mutate(
    "uninstall",
    async () => {},
    (db) => {
      verifyScope(scope)
      const row = installedRow(db, packageId, scope)
      if (row) {
        const decoded = decodePluginPackageV2(JSON.parse(String(row.manifest_json)))
        if (!decoded.ok) throw new PackagesStoreError("integrity", "Installed package definition cannot be read")
        const ids = decoded.value.entries.map((entry) => packageComponentId(decoded.value.id, scope.scopeKey, entry.id))
        releaseConnectionBindings(db, ids, new Date().toISOString())
        if (row.materialization === "link" && row.source_key) setNativePluginPackageState(db, scope.scopeKey, String(row.source_key), "removed")
        db.prepare("DELETE FROM packages WHERE pkg = ?").run(row.pkg!)
        if (scope.scope === "global" && (row.preinstalled === 1 || isSeedPreinstalled === true))
          db.prepare("INSERT OR REPLACE INTO preinstalled_tombstones (package_id, uninstalled_at) VALUES (?, ?)").run(packageId, new Date().toISOString())
      }
      return { value: { removed: !!row }, afterCommit: packageAfterCommit(scope) }
    },
  )
}

export function setPackageState(
  store: PackagesStore,
  userDataPath: string,
  packageId: string,
  scopeInput: PackageScope,
  enabled: boolean,
  platform: TargetPlatform | undefined = hostTargetPlatform(),
) {
  const scope = packageScope(scopeInput)
  return store.mutate(
    "set-state",
    async () => {
      const row = store.read((db) => installedRow(db, packageId, scope))
      if (!row) throw new PackagesStoreError("integrity", "Package is not installed")
      const decoded = decodePluginPackageV2(JSON.parse(String(row.manifest_json)))
      if (!decoded.ok) throw new PackagesStoreError("integrity", "Invalid installed package manifest")
      if (enabled && decoded.value.materialization === "copy")
        verifyPackageTree(
          join(layoutPaths(userDataPath).packages, String(row.content_digest).slice(7)),
          installedTreeOrFail(decoded.value, platform),
        )
      return decoded.value
    },
    (db, manifest) => {
      verifyScope(scope)
      if (enabled) requireHostCodeState(db, packageId, scope.scopeKey)
      if (manifest.materialization === "link" && manifest.risk.hostCode) {
        const row = installedRow(db, packageId, scope)
        if (row?.source_key) setNativePluginPackageState(db, scope.scopeKey, String(row.source_key), enabled ? "enabled" : "disabled")
      }
      db.prepare(
        "UPDATE packages SET desired_state = ?, updated_at = ? WHERE package_id = ? AND scope = ? AND scope_key = ?",
      ).run(enabled ? "enabled" : "disabled", new Date().toISOString(), packageId, scope.scope, scope.scopeKey)
      db.prepare(
        "UPDATE components SET enabled = CASE WHEN kind <> 'opencode-plugin' THEN ? ELSE ? AND EXISTS (SELECT 1 FROM grants g JOIN packages p ON p.pkg = g.pkg WHERE g.pkg = components.pkg AND g.capability = 'host-code' AND g.manifest_digest = p.manifest_digest AND g.source_key = p.source_key) END WHERE pkg IN (SELECT pkg FROM packages WHERE package_id = ? AND scope = ? AND scope_key = ?)",
      ).run(Number(enabled), Number(enabled), packageId, scope.scope, scope.scopeKey)
      return { value: undefined, afterCommit: packageAfterCommit(scope) }
    },
  )
}

export function setComponentState(
  store: PackagesStore,
  userDataPath: string,
  packageId: string,
  scopeInput: PackageScope,
  entryId: string,
  enabled: boolean,
  platform: TargetPlatform | undefined = hostTargetPlatform(),
) {
  const scope = packageScope(scopeInput)
  return store.mutate(
    "set-state",
    async () => {
      const row = store.read((db) => installedRow(db, packageId, scope))
      if (!row) throw new PackagesStoreError("integrity", "Package is not installed")
      const decoded = decodePluginPackageV2(JSON.parse(String(row.manifest_json)))
      if (!decoded.ok || !decoded.value.entries.some((entry) => entry.id === entryId))
        throw new PackagesStoreError("integrity", "Installed component is unavailable")
      if (enabled && decoded.value.materialization === "copy")
        verifyPackageTree(
          join(layoutPaths(userDataPath).packages, String(row.content_digest).slice(7)),
          installedTreeOrFail(decoded.value, platform),
        )
    },
    (db) => {
      verifyScope(scope)
      const row = installedRow(db, packageId, scope)
      if (!row) throw new PackagesStoreError("integrity", "Package is not installed")
      if (enabled) requireHostCodeState(db, packageId, scope.scopeKey)
      db.prepare(
        "UPDATE components SET enabled = ? AND (kind <> 'opencode-plugin' OR EXISTS (SELECT 1 FROM grants g JOIN packages p ON p.pkg = g.pkg WHERE g.pkg = components.pkg AND g.capability = 'host-code' AND g.manifest_digest = p.manifest_digest AND g.source_key = p.source_key)) WHERE pkg = ? AND entry_id = ?",
      ).run(Number(enabled), row.pkg!, entryId)
      if (enabled && db.prepare("SELECT 1 FROM components WHERE pkg = ? AND enabled = 1 LIMIT 1").get(row.pkg!))
        db.prepare("UPDATE packages SET desired_state = 'enabled' WHERE pkg = ?").run(row.pkg!)
      return { value: undefined, afterCommit: packageAfterCommit(scope) }
    },
  )
}

/** The tree a copied package installs on `platform`; a package with no build for it is damaged here, never repaired. */
function installedTreeOrFail(manifest: Extract<PluginPackageV2, { materialization: "copy" }>, platform: TargetPlatform | undefined) {
  const tree = installedPackageTree(manifest, platform)
  if (!tree) throw new PackagesStoreError("integrity", "Package has no build for this computer")
  return tree
}

function installedRow(db: Reader | Writer, packageId: string, scope: ReturnType<typeof packageScope>) {
  return db
    .prepare("SELECT * FROM packages WHERE package_id = ? AND scope = ? AND scope_key = ?")
    .get(packageId, scope.scope, scope.scopeKey)
}

function verifyScope(scope: ReturnType<typeof packageScope>) {
  if (scope.projectPath && realpathSync(scope.projectPath) !== scope.projectPath)
    throw new PackagesStoreError("scope-moved", "Installed project identity has moved")
}

function packageOptions(db: Reader, pkg: number): PackageOptions {
  return Object.fromEntries(
    db
      .prepare("SELECT key,value_json FROM package_options WHERE pkg = ?")
      .all(pkg)
      .map((row) => [String(row.key), JSON.parse(String(row.value_json))]),
  )
}

export function validatePackageOptions(manifest: PluginPackageV2, options: PackageOptions) {
  for (const [key, value] of Object.entries(options)) {
    const definition = manifest.options?.[key]
    if (!definition) throw new PackagesStoreError("integrity", `Unknown package option ${key}`)
    const valid =
      typeof value === "object"
        ? !!value && Object.keys(value).length === 1 && typeof value.secret === "string"
        : typeof value === definition.type && (typeof value !== "number" || Number.isFinite(value))
    if (!valid) throw new PackagesStoreError("integrity", `Invalid package option ${key}`)
    if (definition.sensitive && typeof value !== "object")
      throw new PackagesStoreError("integrity", `Sensitive option ${key} must be a credential reference`)
  }
}

export function preparePackageSecrets(
  store: PackagesStore,
  userDataPath: string,
  tx: Staging,
  manifest: PluginPackageV2,
  scope: ReturnType<typeof packageScope>,
  options: PackageOptions,
  values: ReadonlyMap<string, string> | undefined,
  pkg: number | undefined,
  componentNames?: ReadonlyMap<string, string>,
) {
  const paths = layoutPaths(userDataPath)
  const key = packageKey(scope.scope, scope.scopeKey, manifest.id)
  const occupied = new Set<string>()
  const names = new Map(
    manifest.entries.map((entry) => [
      entry.id,
      componentNames?.get(entry.id) ?? pluginHostName(entry, manifest.id, occupied, () => true),
    ]),
  )
  const optionValues = {
    ...Object.fromEntries(
      Object.entries(manifest.options ?? {}).flatMap(([key, option]) =>
        option.default === undefined ? [] : [[key, option.default]],
      ),
    ),
    ...options,
  }
  const previous =
    pkg === undefined
      ? []
      : store.read((db) =>
          db.prepare("SELECT secret_id, credential_path, tx_id FROM package_secrets WHERE pkg = ?").all(pkg),
        )
  return manifest.secrets.flatMap((need) => {
    const old = previous.find((row) => row.secret_id === need.id)
    const consumers = manifest.entries.filter(
      (entry) => entry.id === need.componentId || referencesSecret(entry, need.id, optionValues),
    )
    const official = consumers.flatMap((entry) => {
      const name = officialConnectorName(entry)
      return name ? [{ entry, name }] : []
    })
    const directories = [
      ...consumers.flatMap((entry) =>
        entry.kind === "mcp" && !officialConnectorName(entry)
          ? [join(paths.mcpSecrets, names.get(entry.id)!, tx.txId)]
          : [],
      ),
      ...(need.componentId === "$package" ||
      consumers.some((entry) => entry.kind !== "mcp") ||
      referencesSecret(options, need.id) ||
      Object.values(manifest.options ?? {}).some((option) => referencesSecret(option.default, need.id))
        ? [join(paths.packageSecrets, key, tx.txId)]
        : []),
    ]
    const parents = [
      ...new Set([
        ...directories.map((dir) => dirname(dir)),
        ...official.map((item) => join(paths.connectorSecrets, item.name)),
      ]),
    ]
    const retained = previous.filter((row) => row.secret_id === need.id)
    if (
      !values?.has(need.id) &&
      retained.length === parents.length &&
      parents.every((parent) => retained.some((row) => dirname(dirname(String(row.credential_path))) === parent))
    )
      return retained.map((row) => ({ id: need.id, path: String(row.credential_path), txId: String(row.tx_id) }))
    const value =
      values?.get(need.id) ??
      (old
        ? official.length
          ? readOfficialConnectorSecret(paths.engine, official[0]!.name, String(old.credential_path).split("/").at(-2)!)
          : readFileSync(String(old.credential_path), "utf8")
        : undefined)
    if (value === undefined) return []
    const recipes = official.map(({ entry, name }) => ({
      id: need.id,
      path: prepareOfficialConnector(tx, paths.engine, name, value, names.get(entry.id)!),
      txId: tx.txId,
    }))
    return [
      ...recipes,
      ...[...new Set(directories)].map((dir) => {
        tx.registerSecretDir(dir)
        mkdirSync(dir, { recursive: true, mode: 0o700 })
        const file = join(dir, encodeURIComponent(need.id).replaceAll(".", "%2E"))
        writeLayerFile(file, value)
        return { id: need.id, path: file, txId: tx.txId }
      }),
    ]
  })
}

function referencesSecret(value: unknown, id: string, options?: PackageOptions): boolean {
  if (!value || typeof value !== "object") return false
  if ("secret" in value && value.secret === id) return true
  if ("option" in value && typeof value.option === "string" && referencesSecret(options?.[value.option], id))
    return true
  return Object.values(value).some((child) => referencesSecret(child, id, options))
}

/** Product write routes share the ledger check; consent is never inferred from enabled or project trust. */
export function requireHostCodeState(db: Reader | Writer, packageId: string, scopeKey: string) {
  const rows = db
    .prepare(
      "SELECT c.tripped_at, p.source_key, g.pkg AS granted FROM packages p JOIN components c ON c.pkg = p.pkg LEFT JOIN grants g ON g.pkg = p.pkg AND g.capability = 'host-code' AND g.manifest_digest = p.manifest_digest AND g.source_key = p.source_key WHERE p.package_id = ? AND p.scope_key = ? AND c.kind = 'opencode-plugin'",
    )
    .all(packageId, scopeKey)
  if (rows.some((row) => !row.granted)) throw new PackagesStoreError("integrity", "consent-required")
  if (rows.some((row) => row.tripped_at)) throw new PackagesStoreError("integrity", "quarantined")
}
