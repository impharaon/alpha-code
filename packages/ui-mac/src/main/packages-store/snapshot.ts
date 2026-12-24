import { officialConnectorAvailable } from "../official-connector-resources"
import { preparePluginData } from "../plugin-package-data"
import { canonicalJson, decodePluginPackageV2, installedExecutables, sha256Hex, type Sha256, type TargetPlatform } from "@codepuppy/kernel"
import { hostTargetPlatform } from "../platform"
import { join } from "node:path"
import { readFileSync, readdirSync, existsSync, rmSync, chmodSync } from "node:fs"
import type { ExtensionRuntimeSnapshotV1, OpenCodePluginBinding } from "../../../../ext/host/shared/extension-runtime-snapshot"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../../ext/host/main/layer-file"
import { PackagesStoreError, type Reader } from "./index"
import { packageKey } from "./names"
import { EXTENSIONS_CONSENT_VERSION } from "../../../../ext/host/main/codepuppy-ext-trust"
import { readInstallMetadata } from "../../../../ext/host/shared/package-install-metadata"
import { runtimeSnapshotCache, skillProjectionLeaf } from "../../../../ext/host/shared/extension-runtime-snapshot-read"

const written = new Set<(revision: number) => void>()
/** Server forwards each published revision to the sidecar as `codepuppy.runtime-snapshot.changed`. */
export function onRuntimeSnapshotWritten(listener: (revision: number) => void) {
  written.add(listener)
  return () => void written.delete(listener)
}

export function extensionRuntimeSnapshot(db: Reader, userDataPath: string, pluginData: string, platform: TargetPlatform | undefined = hostTargetPlatform()): ExtensionRuntimeSnapshotV1 {
  const paths = layoutPaths(userDataPath)
  const packages: ExtensionRuntimeSnapshotV1["packages"] = db.prepare("SELECT * FROM packages ORDER BY pkg").all().flatMap((row) => {
    const decoded = decodePluginPackageV2(JSON.parse(String(row.manifest_json)))
    if (!decoded.ok) throw new PackagesStoreError("integrity", `Invalid installed manifest for ${row.package_id}`)
    const manifest = decoded.value
    const metadata = readInstallMetadata(row.install_metadata_json)
    const grants = db.prepare("SELECT capability FROM grants WHERE pkg = ? AND manifest_digest = ? AND (capability <> 'host-code' OR source_key = ?)").all(row.pkg!, row.manifest_digest!, row.source_key!).map((grant) => String(grant.capability))
    const admitted = manifest.entries.filter(entry => entry.kind !== "opencode-plugin" || grants.includes("host-code"))
    if (!admitted.length && (manifest.entries.length > 0 || row.desired_state !== "enabled")) return []
    const occupied = new Set<string>()
    const packageRoot = manifest.materialization === "copy" ? join(paths.packages, String(row.content_digest).replace(/^sha256:/, "")) : String(row.link_root)
    const components = db.prepare("SELECT * FROM components WHERE pkg = ?").all(row.pkg!)
    const secrets = db.prepare("SELECT secret_id, credential_path FROM package_secrets WHERE pkg = ? ORDER BY rowid").all(row.pkg!)
    const secretRefs = Object.fromEntries(manifest.secrets.flatMap((need) => {
      const refs = secrets.filter((secret) => secret.secret_id === need.id)
      const ref = refs.find((secret) => String(secret.credential_path).startsWith(paths.packageSecrets + "/")) ?? refs[0]
      return ref ? [[need.id, `{file:${ref.credential_path}}`]] : []
    }))
    const entries = admitted.map((entry) => {
      const component = components.find((component) => component.entry_id === entry.id)
      if (!component) throw new PackagesStoreError("integrity", `Missing installed component ${entry.id}`)
      const hostCode: OpenCodePluginBinding | undefined = entry.kind !== "opencode-plugin" ? undefined : manifest.materialization === "link"
        ? { materialization: "link", sourceKey: String(row.source_key), policyResources: JSON.parse(String(component.policy_resources_json)) as string[] }
        : {
          materialization: "copy", sourceKey: String(row.source_key), policyResources: JSON.parse(String(component.policy_resources_json)) as string[], runtimeDigest: String(component.runtime_digest) as Sha256,
          runtimeRoot: join(paths.runtime, String(component.runtime_digest).replace(/^sha256:/, "")),
          loadTarget: join(paths.runtime, String(component.runtime_digest).replace(/^sha256:/, ""), ".entries", sha256Hex(new TextEncoder().encode(entry.id)).slice(0, 32)),
        }
      return { entry, ...( ["skill", "agent", "command", "mcp"].includes(entry.kind) ? { hostName: String(component.name) } : {}), enabled: row.desired_state === "enabled" && component.enabled === 1 && officialConnectorAvailable(paths.engine, entry, secretRefs), tripped: component.tripped_at !== null, ...(hostCode ? { hostCode } : {}) }
    })
    const options = Object.fromEntries(db.prepare("SELECT key, value_json FROM package_options WHERE pkg = ?").all(row.pkg!).map((option) => [String(option.key), JSON.parse(String(option.value_json))]))

    return [{ packageId: manifest.id, provider: manifest.provider, name: manifest.name,
      scope: row.scope === "global" ? "global" as const : { scopeKey: String(row.scope_key), projectPath: String(row.project_path) },
      manifestDigest: String(row.manifest_digest) as Sha256, packageRoot, pluginData, hostCode: admitted.some(entry => entry.kind === "opencode-plugin"),
      // §4.9 item 5: the sidecar renders native commands without the manifest; a host with no build gets none, so each connector fails by name.
      ...(manifest.materialization === "copy" && manifest.platformTrees !== undefined ? { executables: { ...installedExecutables(manifest, platform) } } : {}),
      entries, secrets: manifest.secrets, ...(manifest.options ? { optionDefs: manifest.options } : {}), ...(manifest.defaults ? { defaults: manifest.defaults } : {}), ...(metadata.mcpVersions ? { mcpVersions: metadata.mcpVersions } : {}), options, secretRefs, grants,
    }]
  })
  return {
    v: 1, revision: Number(db.prepare("SELECT count(*) AS revision FROM tx_log WHERE state IN ('committed','done')").get()?.revision ?? 0),
    projectTrust: db.prepare("SELECT scope_key, project_path, decision FROM project_trust WHERE prompt_version = ? ORDER BY scope_key").all(EXTENSIONS_CONSENT_VERSION).map((row) => ({ scopeKey: String(row.scope_key), projectPath: String(row.project_path), decision: row.decision === "trusted" ? "trusted" : "denied" })),
    enabledSkillDirs: packages.flatMap((pkg) => pkg.entries.flatMap(({ entry, enabled, tripped }) => entry.kind === "skill" && enabled && !tripped ? [{ scope: pkg.scope === "global" ? "global" as const : { scopeKey: pkg.scope.scopeKey }, dir: skillProjectionDirectory(userDataPath, pkg, entry.id) }] : [])), packages,
  }
}

export function writeRuntimeSnapshot(db: Reader, userDataPath: string, pluginData: string, platform: TargetPlatform | undefined = hostTargetPlatform()) {
  const snapshot = extensionRuntimeSnapshot(db, userDataPath, pluginData, platform)
  for (const pkg of snapshot.packages) preparePluginData(pluginData, pkg.packageId)
  const live = new Set<string>()
  for (const pkg of snapshot.packages) for (const item of pkg.entries) if (item.entry.kind === "skill" && item.enabled && !item.tripped) {
    const dir = skillProjectionDirectory(userDataPath, pkg, item.entry.id)
    live.add(packageKey(pkg.scope === "global" ? "global" : "project", pkg.scope === "global" ? "" : pkg.scope.scopeKey, pkg.packageId))
    writeLayerFile(join(dir, "SKILL.md"), readFileSync(join(pkg.packageRoot, item.entry.sourcePath)))
  }
  const paths = layoutPaths(userDataPath)
  if (existsSync(paths.engineSkills)) for (const key of readdirSync(paths.engineSkills)) if (!live.has(key)) rmSync(join(paths.engineSkills, key), { recursive: true, force: true })
  writeLayerFile(paths.runtimeSnapshot, canonicalJson(snapshot) + "\n")
  chmodSync(paths.runtimeSnapshot, 0o400)
  // Only after the atomic publication: a reader told about this revision must be able to read it.
  runtimeSnapshotCache().notify(paths.engine, snapshot.revision)
  for (const listener of [...written]) listener(snapshot.revision)
}

function skillProjectionDirectory(userDataPath: string, pkg: ExtensionRuntimeSnapshotV1["packages"][number], entryId: string) {
  return join(layoutPaths(userDataPath).engineSkills, skillProjectionLeaf(pkg, entryId))
}
