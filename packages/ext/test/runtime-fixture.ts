import { runtimeSnapshotPath } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { canonicalJson, renderInstalledSkill, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import type { ExtensionRuntimeSnapshotV1 } from "../../ui-mac/src/shared/extension-runtime-snapshot"
import type { InstalledPluginSettingsV1 } from "../../ui-mac/src/shared/installed-plugin-settings"
import { packageKey } from "../../ui-mac/src/shared/package-key"
import { layoutPaths } from "../../ui-mac/src/main/user-data-layout"
import { tryCodePuppyBootstrap } from "../../util/src/codepuppy-bootstrap"
import { writeFileAtomicSync } from "../../ui-mac/src/main/ext-atomic-fs"
import type { PackageAllowSetV3 } from "../src/package-scope"

type RuntimePackage = ExtensionRuntimeSnapshotV1["packages"][number]
const fixtures = new Map<string, { revision: number; packages: Map<string, RuntimePackage>; membership: PackageAllowSetV3; projectTrust: ExtensionRuntimeSnapshotV1["projectTrust"] }>()
function fixture(root: string) {
  const previous = fixtures.get(root)
  if (previous) return previous
  const value = { revision: 0, projectTrust: [] as ExtensionRuntimeSnapshotV1["projectTrust"], packages: new Map<string, RuntimePackage>(), membership: { v: 3 as const, keys: [], scoped: [], mcp: [] } }
  fixtures.set(root, value)
  return value
}

/** Recorded plugin definitions enter the same main-owned snapshot shape as production. */
export function addRuntimePackage(root: string, input: {
  key: string
  description: Pick<PluginPackageV2, "name" | "provider" | "entries" | "secrets" | "options" | "defaults">
  hostNames: Record<string, string>
  pluginRoot: string
  packageId?: string
  dataHome?: string
}) {
  const id = input.packageId ?? "fixture:" + input.key.replace(/^bundle--/, "")
  const key = "bundle--" + packageKey("global", "", id)
  const names = new Map(Object.entries(input.hostNames))
  for (const entry of input.description.entries) if (entry.kind === "mcp" && input.hostNames[entry.id]) names.set(entry.sourceName, input.hostNames[entry.id]!)
  for (const entry of input.description.entries) if (entry.kind === "skill" && existsSync(join(input.pluginRoot, entry.sourcePath))) writeFileSync(join(input.pluginRoot, entry.sourcePath), renderInstalledSkill(entry, readFileSync(join(input.pluginRoot, entry.sourcePath)), names))
  const pkg: RuntimePackage = { packageId: id, name: input.description.name, provider: input.description.provider, packageRoot: input.pluginRoot,
    pluginData: input.dataHome ?? join(root, "data"), scope: "global", hostCode: false,
    manifestDigest: `sha256:${sha256Hex(new TextEncoder().encode(canonicalJson(input.description)))}`,
    entries: input.description.entries.map(entry => ({ entry, hostName: input.hostNames[entry.id], enabled: true, tripped: false })),
    secrets: input.description.secrets, optionDefs: input.description.options, defaults: input.description.defaults, options: {}, secretRefs: {}, grants: [],
  }
  fixture(root).packages.set(key, pkg)
  // Fixture callers may still label a package for readable test controls; only the snapshot is written.
  fixture(root).packages.set(input.key, pkg)
  return key
}

export function runtimeFixtureMembership(root: string) { return structuredClone(fixture(root).membership) }
export function runtimeFixtureSettings(root: string, key: string): InstalledPluginSettingsV1 {
  const pkg = fixture(root).packages.get(key)!
  return { packageId: pkg.packageId, dataHome: pkg.pluginData, values: pkg.options, secretRefs: pkg.secretRefs, versions: {}, mcpVersions: {} }
}
export function saveRuntimeFixtureSettings(root: string, key: string, settings: InstalledPluginSettingsV1) {
  const pkg = fixture(root).packages.get(key)!
  pkg.options = settings.values
  pkg.secretRefs = settings.secretRefs
  publishRuntimeMembership(root, fixture(root).membership)
}

/** A test control notation for entry and project on/off changes; it is never persisted as a second store. */
export function publishRuntimeMembership(root: string, membership: PackageAllowSetV3) {
  const state = fixture(root)
  state.membership = structuredClone(membership)
  const packages = [...new Set(state.packages.values())].flatMap((pkg): RuntimePackage[] => {
    const aliases = [...state.packages].filter(([, value]) => value === pkg).map(([key]) => key)
    const global = aliases.some(key => membership.keys.includes(key))
    const scope = membership.scoped.find(item => item.kind === "bundle" && aliases.includes("bundle--" + item.name))
    const entries = pkg.entries.map(item => ({ ...item, enabled: global || !!scope || !!item.hostName && (membership.keys.includes(item.entry.kind + "--" + item.hostName) || membership.scoped.some(member => member.kind === item.entry.kind && member.name === item.hostName) || membership.mcp.some(member => member.name === item.hostName && member.enabled)) }))
    if (!entries.some(item => item.enabled)) return []
    const scoped = scope ?? membership.scoped.find(member => entries.some(item => item.enabled && item.entry.kind === member.kind && item.hostName === member.name))
    return [{ ...pkg, entries, scope: global || entries.some(item => membership.keys.includes(item.entry.kind + "--" + item.hostName)) ? "global" : scoped ? { scopeKey: sha256Hex(new TextEncoder().encode(scoped.projectPath)), projectPath: scoped.projectPath } : "global" }]
  })
  for (const member of membership.mcp) {
    if (packages.some(pkg => pkg.entries.some(item => item.entry.kind === "mcp" && item.hostName === member.name))) continue
    const scope = membership.scoped.find(item => item.kind === "mcp" && item.name === member.name)
    packages.push({ packageId: "fixture:mcp-" + member.name, name: member.name, provider: "mcp-registry", scope: scope ? { scopeKey: sha256Hex(new TextEncoder().encode(scope.projectPath)), projectPath: scope.projectPath } : "global",
      manifestDigest: `sha256:${"a".repeat(64)}`, packageRoot: root, pluginData: root, hostCode: false, entries: [{ entry: { id: "mcp:" + member.name, kind: "mcp", sourcePath: "server.json", sourceName: member.name, transport: "http", url: ["https://example.test/mcp"], headers: {} }, hostName: member.name, enabled: member.enabled || !!scope, tripped: false }], secrets: [], options: {}, secretRefs: {}, grants: [] })
  }
  const snapshot: ExtensionRuntimeSnapshotV1 = { v: 1, revision: ++state.revision, projectTrust: state.projectTrust, packages,
    enabledSkillDirs: packages.flatMap(pkg => pkg.entries.flatMap(item => {
      if (item.entry.kind !== "skill" || !item.enabled) return []
      const userData = tryCodePuppyBootstrap()?.paths.userData ?? join(root, "test-userdata")
      const dir = join(layoutPaths(userData).engineSkills, packageKey(pkg.scope === "global" ? "global" : "project", pkg.scope === "global" ? "" : pkg.scope.scopeKey, pkg.packageId), sha256Hex(new TextEncoder().encode(item.entry.id)).slice(0, 32))
      mkdirSync(dir, { recursive: true })
      writeFileSync(join(dir, "SKILL.md"), readFileSync(join(pkg.packageRoot, item.entry.sourcePath)))
      return [{ dir, scope: pkg.scope === "global" ? "global" as const : { scopeKey: pkg.scope.scopeKey } }]
    })),
  }
  mkdirSync(root, { recursive: true })
  writeFileAtomicSync(runtimeSnapshotPath(root), JSON.stringify(snapshot))
}

export function publishRuntimeTrust(root: string, projectPath: string, granted: boolean) {
  const state = fixture(root)
  state.projectTrust = [...state.projectTrust.filter(entry => entry.projectPath !== projectPath), { scopeKey: sha256Hex(new TextEncoder().encode(projectPath)), projectPath, decision: granted ? "trusted" : "denied" }]
  publishRuntimeMembership(root, state.membership)
}
export function clearRuntimeTrust(root: string) {
  const state = fixture(root)
  state.projectTrust = []
  publishRuntimeMembership(root, state.membership)
}
