import { existsSync } from "node:fs"
import { installedPackages } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"

/** Missing credentials come from the declaration and live ledger references, including remote headers and official recipes. */
export function connectorSecretNeed(server: string): { fields: string[]; packageId?: string } | undefined {
  for (const pkg of installedPackages().filter(pkg => pkg.scope === "global")) {
    const component = pkg.entries.find(item => item.entry.kind === "mcp" && item.hostName === server)
    if (!component) continue
    const paths = packagesStore().read(db => db.prepare("SELECT secret_id, credential_path FROM package_secrets WHERE pkg = ?").all(pkg.pkg))
    const fields = pkg.manifest.secrets.filter(need => need.componentId === component.entry.id && !paths.some(path => path.secret_id === need.id && existsSync(String(path.credential_path)))).map(need => need.label)
    if (fields.length) return { fields, packageId: pkg.manifest.id }
  }
}
