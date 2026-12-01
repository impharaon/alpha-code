import { canonicalJson } from "@codepuppy/kernel"

import { packagesStore } from "./service"
import { installedPackages } from "./queries"
import { packageAfterCommit, packageScope, preparePackageSecrets, validatePackageOptions, type PackageScope, type PackageOptions } from "./packages"
import { PackagesStoreError } from "./index"

export function savePackageConfiguration(userDataPath: string, input: { packageId: string; scope: PackageScope; options?: unknown; secrets?: unknown; mcpVersions?: unknown }) {
  const store = packagesStore()
  const scope = packageScope(input.scope)
  return store.mutate("save-config", async tx => {
    const installed = installedPackages().find(item => item.manifest.id === input.packageId && item.scopeKey === scope.scopeKey)
    if (!installed) throw new PackagesStoreError("integrity", "Package is not installed in this scope")
    const options: PackageOptions = store.read(db => Object.fromEntries(db.prepare("SELECT key,value_json FROM package_options WHERE pkg = ?").all(installed.pkg).map(row => [String(row.key), JSON.parse(String(row.value_json))])))
    const values = new Map<string, string>()
    if (input.secrets !== undefined) {
      if (!record(input.secrets)) throw Error("Invalid package credentials")
      for (const [id, value] of Object.entries(input.secrets)) {
        if (!installed.manifest.secrets.some(need => need.id === id) || typeof value !== "string") throw Error("Undeclared package credential")
        values.set(id, value)
      }
    }
    if (input.options !== undefined) {
      if (!record(input.options)) throw Error("Invalid package settings")
      for (const [key, value] of Object.entries(input.options)) {
        const option = installed.manifest.options?.[key]
        if (!option || typeof value !== option.type || typeof value === "number" && !Number.isFinite(value)) throw Error("Invalid package option: " + key)
        if (!option.sensitive) { options[key] = value as string | number | boolean; continue }
        const need = installed.manifest.secrets.find(need => need.componentId === "$package" && need.label === key)
        if (!need) throw Error("Undeclared sensitive package option")
        options[key] = { secret: need.id }
        values.set(need.id, String(value))
      }
    }
    validatePackageOptions(installed.manifest, options)
    const metadata = { ...installed.metadata }
    if (input.mcpVersions !== undefined) {
      if (!record(input.mcpVersions)) throw Error("Invalid connector versions")
      metadata.mcpVersions = { ...metadata.mcpVersions }
      for (const [id, version] of Object.entries(input.mcpVersions)) {
        const entry = installed.manifest.entries.find(entry => entry.id === id)
        if (typeof version !== "string" || entry?.kind !== "mcp" || entry.transport !== "stdio" || !entry.floatingVersion) throw Error("Undeclared connector version")
        metadata.mcpVersions[id] = version
      }
    }
    const secrets = preparePackageSecrets(store, userDataPath, tx, installed.manifest, scope, options, values, installed.pkg, new Map(installed.entries.map(item => [item.entry.id, item.hostName])))
    return { installed, options, metadata, secrets }
  }, (db, prepared) => {
    const pkg = prepared.installed.pkg
    db.prepare("DELETE FROM package_options WHERE pkg = ?").run(pkg)
    for (const [key, value] of Object.entries(prepared.options)) db.prepare("INSERT INTO package_options VALUES (?,?,?)").run(pkg, key, canonicalJson(value))
    db.prepare("DELETE FROM package_secrets WHERE pkg = ?").run(pkg)
    for (const secret of prepared.secrets) db.prepare("INSERT INTO package_secrets VALUES (?,?,?,?)").run(pkg, secret.id, secret.path, secret.txId)
    db.prepare("UPDATE packages SET install_metadata_json = ?, updated_at = ? WHERE pkg = ?").run(canonicalJson(prepared.metadata), new Date().toISOString(), pkg)
    return { value: undefined, afterCommit: packageAfterCommit(scope) }
  })
}
function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
