import type { EntryV2, PackageId, PluginDefaults, PluginOption, Provider, SecretNeed, Sha256 } from "@codepuppy/kernel"

import type { OpenCodePluginBinding } from "@opencode/schema/codepuppy-runtime-plugins"
export type { OpenCodePluginBinding } from "@opencode/schema/codepuppy-runtime-plugins"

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
    /** KR 5 platform packages only: this host's executable name → path under packageRoot. */
    executables?: Record<string, string>
    pluginData: string
    hostCode: boolean
    entries: Array<{
      entry: EntryV2
      hostName?: string
      enabled: boolean
      tripped: boolean
      hostCode?: OpenCodePluginBinding
    }>
    secrets: SecretNeed[]
    optionDefs?: Record<string, PluginOption>
    defaults?: PluginDefaults
    mcpVersions?: Record<string, string>
    options: Record<string, string | number | boolean | { secret: string }>
    secretRefs: Record<string, string>
    grants: string[]
  }>
}

/**
 * #2000 U-53: the add-on install commands (`setup.addon.command`, word for word) of the installed, enabled local connectors. A
 * package is installed only after the user approved its install plan on the card, so these are the approved commands. The
 * shell request that runs one exactly as declared asks once like a software install (ext policy), and main runs that command
 * outside the fence (package-manager-plan.ts); any other command keeps the fence.
 */
export function declaredAddonCommands(snapshot: Pick<ExtensionRuntimeSnapshotV1, "packages"> | undefined): readonly (readonly string[])[] {
  return (snapshot?.packages ?? []).flatMap((pkg) =>
    pkg.entries.flatMap(({ entry, enabled, tripped }) =>
      enabled && !tripped && entry.kind === "mcp" && entry.transport === "stdio" && entry.setup?.addon?.command.length ? [entry.setup.addon.command] : [],
    ),
  )
}

/** The add-on command as the card shows it and 「始终允许」 saves it: its words, quoted only where the shell would split them. */
export function addonCommandText(command: readonly string[]): string {
  return command.map((word) => (/^[\w@%+=:,./-]+$/.test(word) ? word : `'${word.replaceAll("'", `'\\''`)}'`)).join(" ")
}
