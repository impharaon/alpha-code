import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

/** The desktop's bundled assets, independent of installation state. */
export function resourcesRoot() {
  return process.versions.electron && !process.defaultApp ? process.resourcesPath : join(dirname(fileURLToPath(import.meta.url)), "../../resources")
}
