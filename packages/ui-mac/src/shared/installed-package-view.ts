import type { AppEnvironment } from "../../../ext/host/main/codepuppy-environment"
import type { InstallReceiptType, InstallReceiptOrigin } from "../preload/types"
import type { PackageGraphAnnotationsV1 } from "../../../ext/host/shared/plugin-install"

/** IPC presentation derived from the canonical package rows; none of these views is a ledger. */
export type ScopeIdentity = { kind: "global" } | { kind: "project"; projectPath: string; projectPathHash: string }
export type DesiredState = "enabled" | "disabled"
export type InstallRecordV2 = {
  schemaVersion: 2; id: string; name: string; kind: InstallReceiptType; environment: AppEnvironment; scope: ScopeIdentity
  version?: string; manifestDigest?: string; payloadDigest?: string; grantDigest?: string; channelSequence?: number
  desiredState: DesiredState; generation: number; previousDigest?: string; origin: InstallReceiptOrigin
  files?: string[]; configKey?: string; transaction?: { id: string; state: "committed" | "pending" | "rolled-back" }
  installedAt: string; updatedAt?: string
}
export type PackageGraphNodeV1 = { componentId: string; kind: InstallReceiptType; name: string; required: boolean; manifestDigest: string }
export type PackageChildRefV1 = { kind: InstallReceiptType; name: string }
export type PackageGraphV1 = PackageGraphAnnotationsV1 & {
  packageId: string; envelopeDigest: string; displayName?: string; description?: string; installedGraphDigest: string
  root: PackageGraphNodeV1; children: PackageGraphNodeV1[]
  pluginTree?: { treeDigest: string; storeKey: string }; pluginLink?: { bindingId: string; storeKey: string }
}
export function pluginPackageStoreKey(graph: Pick<PackageGraphV1, "pluginTree" | "pluginLink">) { return graph.pluginTree?.storeKey ?? graph.pluginLink?.storeKey }
