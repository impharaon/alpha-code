// What a Mac app bundle is (its bundle identifier and display name) and where the copies with an identifier are installed.
// One reading shared by editor selection (editor-apps.ts), app connectors (app-endpoints.ts, the install card) and Docker
// detection (container-connectors.ts). The bundle's own Info.plist is the authority; names on disk are only search hints.
import { execFile } from "node:child_process"
import { existsSync, statSync } from "node:fs"
import { homedir } from "node:os"
import { basename, join } from "node:path"

export type Run = (command: string, args: string[]) => Promise<string>
export const run: Run = (command, args) =>
  new Promise((resolve, reject) => execFile(command, args, { timeout: 5_000 }, (error, stdout) => (error ? reject(error) : resolve(String(stdout)))))

export type BundleInfo = { bundleId: string; name: string }
export type AppBundlesDeps = {
  run?: Run
  exists?: (path: string) => boolean
  home?: string
  /** Modification time of a bundle's Info.plist; undefined when it cannot be read (then nothing is cached). */
  modified?: (path: string) => number | undefined
}

const modifiedTime = (path: string) => {
  try {
    return statSync(path).mtimeMs
  } catch {
    return undefined
  }
}

export function createAppBundles(deps: AppBundlesDeps = {}) {
  const exec = deps.run ?? run
  const exists = deps.exists ?? existsSync
  const home = deps.home ?? homedir()
  const modified = deps.modified ?? modifiedTime
  const cache = new Map<string, { at: number; info: BundleInfo | undefined }>()
  const key = (appPath: string, field: string) => exec("/usr/bin/plutil", ["-extract", field, "raw", "-o", "-", join(appPath, "Contents", "Info.plist")]).then((value) => value.trim() || undefined, () => undefined)

  /** The bundle identifier the bundle declares; undefined when there is none. */
  async function bundleId(appPath: string): Promise<string | undefined> {
    return key(appPath, "CFBundleIdentifier")
  }

  /** Identifier and display name, cached by path and Info.plist modification time. */
  async function bundleInfo(appPath: string): Promise<BundleInfo | undefined> {
    const at = modified(join(appPath, "Contents", "Info.plist"))
    const cached = at === undefined ? undefined : cache.get(appPath)
    if (cached && cached.at === at) return cached.info
    const id = await bundleId(appPath)
    const name = id ? (await key(appPath, "CFBundleDisplayName")) ?? (await key(appPath, "CFBundleName")) ?? basename(appPath).replace(/\.app$/i, "") : undefined
    const info = id && name ? { bundleId: id, name } : undefined
    if (at !== undefined) cache.set(appPath, { at, info })
    return info
  }

  /**
   * Installed copies of an app: Spotlight, then the default locations under the given file names (without `.app`), each kept
   * only when its own Info.plist names this identifier.
   */
  async function installedApps(id: string, names: readonly string[] = []): Promise<string[]> {
    const spotlight = await exec("/usr/bin/mdfind", [`kMDItemCFBundleIdentifier == "${id}"`]).catch(() => "")
    const candidates = [
      ...spotlight.split("\n").map((line) => line.trim()).filter((line) => line.endsWith(".app")),
      ...names.flatMap((name) => [`/Applications/${name}.app`, join(home, "Applications", `${name}.app`)]).filter((path) => exists(path)),
    ]
    const found: string[] = []
    for (const path of [...new Set(candidates)]) if ((await bundleId(path)) === id) found.push(path)
    return found
  }

  /**
   * The display name of the first installed copy the fence does not reach (`fenceWritable`: the bundle, an ancestor or anything
   * inside it — processFenceRulesReachBundle); a copy the fence could write never names it.
   */
  async function appName(id: string, fenceWritable: (path: string) => boolean): Promise<string | undefined> {
    const guess = id.split(".").at(-1)
    for (const path of await installedApps(id, guess ? [guess] : [])) {
      if (fenceWritable(path)) continue
      const info = await bundleInfo(path)
      if (info?.bundleId === id) return info.name
    }
  }

  return { bundleId, bundleInfo, installedApps, appName }
}

/** The outermost `*.app` directory an executable sits in (`/Applications/Docker.app/Contents/MacOS/x` → `/Applications/Docker.app`). */
export function outermostAppBundle(executable: string): string | undefined {
  const parts = executable.split("/")
  const index = parts.findIndex((part, at) => at > 0 && part.toLowerCase().endsWith(".app") && part.length > 4)
  return index < 0 ? undefined : parts.slice(0, index + 1).join("/")
}
