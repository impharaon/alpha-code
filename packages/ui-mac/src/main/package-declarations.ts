import { packageView } from "./packages-store/queries"

/** Declarations come from the installed canonical manifest, independent of catalog availability. */
export function createPackageDeclarationResolver() {
  return (packageId: string) => {
    const graph = packageView().packageGraphs.find(graph => graph.packageId === packageId)
    return graph ? { ok: true as const, origin: "installed" as const, declarations: graph.declarations ?? [] } : { ok: false as const, reason: "not-installed" as const }
  }
}
