import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

/** This package, from its sources and from its build output alike. */
export const packageDirectory = () => join(dirname(fileURLToPath(import.meta.url)), "../..")

/** The desktop's bundled assets, independent of installation state. */
export function resourcesRoot() {
  // Electron augments `process`; packages that import this file without electron types (ext) see the plain Node shape.
  const electron = process as NodeJS.Process & { defaultApp?: boolean; resourcesPath: string }
  return process.versions.electron && !electron.defaultApp ? electron.resourcesPath : join(packageDirectory(), "../ext/resources")
}
