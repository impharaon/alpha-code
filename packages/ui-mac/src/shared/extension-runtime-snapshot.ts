import type { EntryV2, PackageId, PluginDefaults, PluginOption, Provider, SecretNeed, Sha256 } from "@codepuppy/kernel"

export type OpenCodePluginBinding =
  | { materialization: "copy"; sourceKey: string; policyResources: readonly string[]; runtimeDigest: Sha256; runtimeRoot: string; loadTarget: string }
  | { materialization: "link"; sourceKey: string; policyResources: readonly string[] }

/** Main publishes references only; this contract can be imported without opening the ledger. */
export type ExtensionRuntimeSnapshotV1 = {
  v: 1
  revision: number
  projectTrust: Array<{ scopeKey: string; projectPath: string; decision: "trusted" | "denied" }>
  enabledSkillDirs: Array<{ scope: "global" | { scopeKey: string }; dir: string }>
  packages: Array<{
    packageId: PackageId
    provider: Provider | "bundled"
    name: string
    scope: "global" | { scopeKey: string; projectPath: string }
    manifestDigest: Sha256
    packageRoot: string
    pluginData: string
    hostCode: boolean
    entries: Array<{ entry: EntryV2; hostName?: string; enabled: boolean; tripped: boolean; hostCode?: OpenCodePluginBinding }>
    secrets: SecretNeed[]
    optionDefs?: Record<string, PluginOption>
    defaults?: PluginDefaults
    mcpVersions?: Record<string, string>
    options: Record<string, string | number | boolean | { secret: string }>
    secretRefs: Record<string, string>
    grants: string[]
  }>
}
