import { installedPackages } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"
import { uninstallPackage, type PackageScope } from "./packages-store/packages"
import type { PackageUpdateClaimWireV1 } from "../shared/package-admission"
import { seedPackageIds } from "./first-party-seed"
import { resourcesRoot } from "./runtime-resources"

export type PackageUninstallOutcomeV1 =
  | {
      ok: true
      packageId: string
      /** 真的被删掉的 child(实物 + record + claim)。 */
      removed: Array<{ kind: string; name: string }>
      /** 留下来的 child 及其具名理由(共享 / 用户自己装过 / legacy / 不受管)。 */
      retained: PackageUpdateClaimWireV1[]
      files: string[]
      warning?: string
    }
  | { ok: false; reason: string; stage: "plan" | "artifacts" | "ledger" }

export type PackageUninstallDepsV1 = { scope?: PackageScope }

export async function uninstallPackageV1(rawPackageId: unknown, deps: PackageUninstallDepsV1): Promise<PackageUninstallOutcomeV1> {
  if (typeof rawPackageId !== "string") return { ok: false, reason: "Invalid package identity", stage: "plan" }
  try {
    const scope = deps.scope ?? "global"
    const installed = installedPackages().find(item => item.manifest.id === rawPackageId && (scope === "global" ? item.scope === "global" : item.scope !== "global" && item.scope.project === scope.project))
    if (!installed) return { ok: false, reason: "Package is not installed in this scope", stage: "plan" }
    const removed = installed.entries.map(item => ({ kind: item.entry.kind, name: item.hostName }))
    await uninstallPackage(packagesStore(), rawPackageId, scope, seedPackageIds(resourcesRoot()).has(rawPackageId))
    return { ok: true, packageId: rawPackageId, removed, retained: [], files: [] }
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : String(cause), stage: "ledger" } }
}
