import { createHash } from "node:crypto"
import { createReadStream, readFileSync, writeFileSync, constants } from "node:fs"
import { access, open, readFile, realpath, stat } from "node:fs/promises"
import { dirname, isAbsolute, join, resolve, sep } from "node:path"
import lock from "../../resources/connector-launchers/lock.json" with { type: "json" }
import { videoBinaryTarget, type LauncherPlatform } from "./binary-target.ts"

export const CONNECTOR_LAUNCHER_BUILD_DIR = "native/connector-launchers/build"
export const launcherPinSet = createHash("sha256").update(JSON.stringify(lock)).digest("hex")
/** In the form `shared-node` the package around the bundle has a Node of its own, which runs npm and the connectors too. */
export type LauncherBundle = { schemaVersion: 1; platform: LauncherPlatform; pinSet: string; form: "expanded" | "archives" | "shared-node"; files: Record<string, string>; preparedFiles?: Record<string, string> }
const FORMS: readonly LauncherBundle["form"][] = ["expanded", "archives", "shared-node"]

/** The two shipped targets (owner 2026-11-26: Apple-silicon Mac, later Windows x64); any other host has no launcher assets. */
export function hostLauncherPlatform(platform: NodeJS.Platform = process.platform, arch: string = process.arch): LauncherPlatform | undefined {
  if (platform === "darwin" && arch === "arm64") return "darwin-arm64"
  if (platform === "win32" && arch === "x64") return "win32-x64"
  return undefined
}

/** The shipped bundle sits in the packaged resources; a dev run reads the same prebuild output the packager copies from. */
export function launcherBundleDirectory(input: { resourcesRoot: string; packaged: boolean; platform: LauncherPlatform }) {
  return input.packaged ? join(input.resourcesRoot, "connector-launchers") : join(input.resourcesRoot, "..", CONNECTOR_LAUNCHER_BUILD_DIR, input.platform === "darwin-arm64" ? "mac-arm64" : "win-x64")
}

export function launcherEntries(platform: LauncherPlatform) {
  const windows = platform === "win32-x64"
  const npm = windows ? "node/node_modules/npm" : "node/lib/node_modules/npm"
  return { uv: `uv/uv${windows ? ".exe" : ""}`, uvx: `uv/uvx${windows ? ".exe" : ""}`, node: windows ? "node/node.exe" : "node/bin/node", npmCli: `${npm}/bin/npm-cli.js`, npxCli: `${npm}/bin/npx-cli.js` }
}

export const safe = (root: string, name: string) => {
  if (!name || isAbsolute(name) || name.split(/[\\/]/).some((part) => part === "..") || /^[a-z]:/i.test(name)) throw Error("launcher member escapes root")
  const file = resolve(root, name)
  if (!file.startsWith(resolve(root) + sep)) throw Error("launcher member escapes root")
  return file
}

const launcherDigests = new WeakMap<typeof createReadStream, Map<string, { version: string; digest: string }>>()

async function launcherFileVersion(file: string) {
  try {
    const info = await stat(file, { bigint: true })
    return `${info.dev}\0${info.ino}\0${info.size}\0${info.mtimeNs}\0${info.ctimeNs}`
  } catch {
    return undefined
  }
}

/**
 * #233: hashed once per file version, the #2000 F7 rule of util codepuppy-file-digest (not imported: this module
 * stays in the bundled-runtime manifest's plain-Node closure). Main verifies the bundle at each engine fork and again when a
 * bundled Node connector first starts; a later check of an unchanged file only stats it, an edited file, even of the same
 * size, is read again. A read counts only if the version was the same before and after it: a file replaced meanwhile is
 * read again, at most three times, then refused. Kept per reader, as there, so a test's reader never shares the cache.
 */
export async function launcherFileDigest(file: string) {
  const read = createReadStream
  const digests = launcherDigests.get(read) ?? new Map<string, { version: string; digest: string }>()
  launcherDigests.set(read, digests)
  for (let attempt = 0; attempt < 3; attempt++) {
    const version = await launcherFileVersion(file)
    const known = digests.get(file)
    if (version !== undefined && known?.version === version) return known.digest
    const hash = createHash("sha256")
    for await (const chunk of read(file)) hash.update(chunk)
    const digest = hash.digest("hex")
    if ((await launcherFileVersion(file)) === version) {
      if (version !== undefined) digests.set(file, { version, digest })
      return digest
    }
    digests.delete(file)
  }
  throw Error(`launcher content kept changing while it was verified: ${file}`)
}


/** The descriptor only needs the shipped inventory's identity; resolveAssets still verifies every byte before use. */
export function readLauncherBundle(directory: string, platform: LauncherPlatform): LauncherBundle {
  const manifest: LauncherBundle = JSON.parse(readFileSync(join(directory, "runtime.json"), "utf8"))
  if (manifest.schemaVersion !== 1 || manifest.platform !== platform || manifest.pinSet !== launcherPinSet || !FORMS.includes(manifest.form) || !manifest.files || typeof manifest.files !== "object")
    throw Error("invalid launcher bundle")
  return manifest
}

export async function checkLauncherBundle(directory: string, platform: LauncherPlatform, expectedFiles?: Record<string, string>): Promise<LauncherBundle> {
  const manifest: LauncherBundle = JSON.parse(await readFile(join(directory, "runtime.json"), "utf8"))
  if (manifest.schemaVersion !== 1 || manifest.platform !== platform || manifest.pinSet !== launcherPinSet || !FORMS.includes(manifest.form) || !manifest.files || typeof manifest.files !== "object" || Array.isArray(manifest.files)) throw Error("invalid launcher bundle")
  if (expectedFiles && (Object.keys(expectedFiles).length !== Object.keys(manifest.files).length || Object.entries(expectedFiles).some(([file, digest]) => manifest.files[file] !== digest))) throw Error("prepared launchers differ from sealed inventory")
  for (const [file, digest] of Object.entries(manifest.files)) {
    const target = safe(directory, file)
    if (!/^[0-9a-f]{64}$/.test(digest) || !(await realpath(target)).startsWith(await realpath(directory) + sep) || await launcherFileDigest(target) !== digest) throw Error(`launcher content mismatch: ${file}`)
  }
  const { node, ...carried } = launcherEntries(platform)
  const own = manifest.form === "shared-node" ? carried : { ...carried, node }
  const required = manifest.form === "archives" ? ["archives/uv", "archives/node"] : Object.values(own)
  for (const file of [...required, ...lock.licenses.map((license) => `licenses/uv/${license.name}`), "licenses/node/LICENSE"]) if (!Object.hasOwn(manifest.files, file)) throw Error(`launcher bundle missing ${file}`)
  if (manifest.form === "archives") {
    if (!manifest.preparedFiles || typeof manifest.preparedFiles !== "object" || Object.values(launcherEntries(platform)).some((file) => !Object.hasOwn(manifest.preparedFiles!, file))) throw Error("launcher archive has no sealed prepared inventory")
    for (const kind of ["uv", "node"] as const) {
      const file = join(directory, "archives", kind)
      if ((await stat(file)).size !== lock[kind].targets[platform].bytes || manifest.files[`archives/${kind}`] !== lock[kind].targets[platform].sha256) throw Error("launcher archive differs from source lock")
    }
    return manifest
  }
  for (const binary of [carried.uv, carried.uvx, ...("node" in own ? [node] : [])]) {
    const file = join(directory, binary)
    const handle = await open(file)
    const header = Buffer.alloc(4096)
    try { await handle.read(header, 0, header.length, 0) } finally { await handle.close() }
    if (videoBinaryTarget(header) !== platform) throw Error(`launcher binary target mismatch: ${binary}`)
    if (platform === "darwin-arm64") await access(file, constants.X_OK)
  }
  const npm = JSON.parse(await readFile(join(directory, dirname(dirname(carried.npmCli)), "package.json"), "utf8"))
  if (npm.version !== lock.node.npmVersion) throw Error("launcher npm version differs from source lock")
  return manifest
}

/** Of a packed copy: takes what the package leaves out of the inventory, and says so when that is the Node. */
export function retainPackagedLaunchers(directory: string, excluded: (relative: string) => boolean) {
  const file = join(directory, "runtime.json")
  const manifest: LauncherBundle = JSON.parse(readFileSync(file, "utf8"))
  const dropped = Object.keys(manifest.files).filter(excluded)
  if (dropped.length === 0) return dropped
  for (const name of dropped) delete manifest.files[name]
  if (dropped.includes(launcherEntries(manifest.platform).node)) manifest.form = "shared-node"
  writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n")
  return dropped
}

export function finalizeLauncherSignatures(resources: string) {
  const directory = join(resources, "connector-launchers")
  const file = join(directory, "runtime.json")
  const manifest: LauncherBundle = JSON.parse(readFileSync(file, "utf8"))
  manifest.files = Object.fromEntries(Object.keys(manifest.files).map((name) => [name, createHash("sha256").update(readFileSync(safe(directory, name))).digest("hex")]))
  writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n")
}

export function connectorNodeSigningOptions(file: string, app: string, entitlements: string) {
  if (resolve(file) !== resolve(app, "Contents/Resources/connector-launchers", launcherEntries("darwin-arm64").node)) return
  return { entitlements, hardenedRuntime: true }
}
