// `#1889` §4.4 item 3: the preinstall seed shipped in the app (resources/catalog-v2/preinstall-seed.json + its ZIPs),
// pinned by resources/first-party-plugins.lock.json. Pure: every function takes the resources root it reads, so the
// maintainer sync script, the offline integrity check and main all use the same decoders.
import { existsSync, readFileSync, readdirSync } from "node:fs"
import { join } from "node:path"
import { KERNEL_REVISION, canonicalJsonBytes, decodePluginPackageV2, installedPackageTree, pluginTreeDigest, sha256Hex, type PluginPackageV2, type TargetPlatform } from "@codepuppy/kernel"
import { readPluginPackageArchive } from "../../../ext/host/shared/ooxml"
import { hostTargetPlatform } from "./platform"

export const PREINSTALL_SEED_SCHEMA = "codepuppy.preinstall-seed.v1"
export const FIRST_PARTY_LOCK_SCHEMA = "codepuppy.first-party-plugins-lock.v1"
export const FIRST_PARTY_RELEASE_SCHEMA = "codepuppy.first-party-release.v1"
export const FIRST_PARTY_RELEASE_REPOSITORY = "impharaon/codepuppy-plugins"
export const PREINSTALL_SEED_PATH = "catalog-v2/preinstall-seed.json"
export const FIRST_PARTY_LOCK_PATH = "first-party-plugins.lock.json"
/** Seed ZIPs live under catalog-v2/; `zipRelPath` is relative to that directory. */
export const SEED_ZIP_DIR = "packages"

export type Sha256Ref = `sha256:${string}`
export type PreinstallSeedPackage = {
  id: string
  version: string
  preinstalled: true
  manifest: PluginPackageV2
  zipRelPath?: string
  zipSha256?: Sha256Ref
  zipBytes?: number
}
export type PreinstallSeedManifestV1 = {
  schema: typeof PREINSTALL_SEED_SCHEMA
  releaseVersion: string
  gitCommit: string
  kernelRevision: number
  packages: readonly PreinstallSeedPackage[]
}
export type FirstPartyPluginsLockV1 = {
  schema: typeof FIRST_PARTY_LOCK_SCHEMA
  releaseVersion: string
  gitCommit: string
  /** sha256 hex of the release-manifest.json bytes the seed was taken from; empty while nothing is seeded. */
  releaseManifestSha256: string
  /** sha256 hex of the committed preinstall-seed.json bytes. */
  preinstallSeedSha256: string
  packages: ReadonlyArray<{ id: string; version: string; zipRelPath: string; zipSha256: Sha256Ref; zipBytes: number }>
}
export type FirstPartyReleasePackageItem = {
  id: string
  version: string
  minKernelRevision: number
  preinstalled: boolean
  distributionSurface: "catalog-v2" | "claude-marketplace-only"
  manifest: PluginPackageV2
  manifestSha256Hex: string
  zipRelPath?: string
  zipSha256?: Sha256Ref
  zipBytes?: number
}
export type FirstPartyReleaseManifestV1 = {
  schema: typeof FIRST_PARTY_RELEASE_SCHEMA
  releaseVersion: string
  gitRepository: typeof FIRST_PARTY_RELEASE_REPOSITORY
  gitCommit: string
  packages: readonly FirstPartyReleasePackageItem[]
}

const HEX64 = /^[0-9a-f]{64}$/
const SHA_REF = /^sha256:[0-9a-f]{64}$/
const COMMIT = /^[0-9a-f]{40}$/
const SEED_ZIP = /^packages\/[A-Za-z0-9._-]+\.zip$/
const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/

export class FirstPartySeedError extends Error {
  constructor(readonly path: string, detail: string) {
    super(`${path}: ${detail}`)
  }
}

const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value)
function text(value: unknown, path: string) {
  if (typeof value !== "string") throw new FirstPartySeedError(path, "expected a string")
  return value
}
function count(value: unknown, path: string) {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new FirstPartySeedError(path, "expected a non-negative integer")
  return value
}

/** SemVer 2.0.0 precedence; undefined when either side is not a SemVer. */
export function compareSemver(left: string, right: string): number | undefined {
  const a = SEMVER.exec(left)
  const b = SEMVER.exec(right)
  if (!a || !b) return undefined
  for (const index of [1, 2, 3]) {
    const diff = Number(a[index]) - Number(b[index])
    if (diff !== 0) return Math.sign(diff)
  }
  if (a[4] === undefined || b[4] === undefined) return a[4] === b[4] ? 0 : a[4] === undefined ? 1 : -1
  const x = a[4].split(".")
  const y = b[4].split(".")
  for (let index = 0; index < Math.max(x.length, y.length); index++) {
    if (x[index] === undefined) return -1
    if (y[index] === undefined) return 1
    const numeric = [/^\d+$/.test(x[index]!), /^\d+$/.test(y[index]!)]
    if (numeric[0] && numeric[1]) { const diff = Number(x[index]) - Number(y[index]); if (diff !== 0) return Math.sign(diff); continue }
    if (numeric[0] !== numeric[1]) return numeric[0] ? -1 : 1
    if (x[index] !== y[index]) return x[index]! < y[index]! ? -1 : 1
  }
  return 0
}

/** Strictly newer; an unparseable version is never newer, so a malformed seed or catalog never upgrades anything. */
export function semverGt(candidate: string, installed: string) {
  return compareSemver(candidate, installed) === 1
}

export function manifestSha256Hex(manifest: PluginPackageV2) {
  return sha256Hex(canonicalJsonBytes(manifest))
}

/** `package:office` → `package.office-<sha256hex>.zip` under catalog-v2/packages/. */
export function seedZipRelPath(id: string, zipSha256: Sha256Ref) {
  return `${SEED_ZIP_DIR}/${id.replace(/[^A-Za-z0-9._-]/g, ".")}-${zipSha256.slice(7)}.zip`
}

function zipFields(input: Record<string, unknown>, path: string, relPath: RegExp | undefined) {
  const present = [input.zipRelPath, input.zipSha256, input.zipBytes].filter(value => value !== undefined).length
  if (present === 0) return {}
  if (present !== 3) throw new FirstPartySeedError(path, "zipRelPath, zipSha256 and zipBytes come together")
  const zipRelPath = text(input.zipRelPath, path + "/zipRelPath")
  if (zipRelPath.split("/").some(part => part === "" || part === "." || part === "..") || (relPath && !relPath.test(zipRelPath)))
    throw new FirstPartySeedError(path + "/zipRelPath", "invalid relative path")
  const zipSha256 = text(input.zipSha256, path + "/zipSha256")
  if (!SHA_REF.test(zipSha256)) throw new FirstPartySeedError(path + "/zipSha256", "expected sha256:<64 hex>")
  return { zipRelPath, zipSha256: zipSha256 as Sha256Ref, zipBytes: count(input.zipBytes, path + "/zipBytes") }
}

function decodedManifest(value: unknown, path: string, id: string, version: string) {
  const decoded = decodePluginPackageV2(value)
  if (!decoded.ok) throw new FirstPartySeedError(path, decoded.errors.map(error => `${error.path}: ${error.detail}`).join("; "))
  if (decoded.value.id !== id || decoded.value.version !== version) throw new FirstPartySeedError(path, "id/version differ from the manifest")
  if (!SEMVER.test(version)) throw new FirstPartySeedError(path, "version is not SemVer")
  return decoded.value
}

export function decodePreinstallSeed(raw: unknown): PreinstallSeedManifestV1 {
  if (!record(raw) || raw.schema !== PREINSTALL_SEED_SCHEMA) throw new FirstPartySeedError("/schema", `expected ${PREINSTALL_SEED_SCHEMA}`)
  if (!Array.isArray(raw.packages)) throw new FirstPartySeedError("/packages", "expected an array")
  const kernelRevision = count(raw.kernelRevision, "/kernelRevision")
  const seen = new Set<string>()
  const packages = raw.packages.map((item, index): PreinstallSeedPackage => {
    const path = `/packages/${index}`
    if (!record(item)) throw new FirstPartySeedError(path, "expected an object")
    const id = text(item.id, path + "/id")
    if (seen.has(id)) throw new FirstPartySeedError(path + "/id", "duplicate package")
    seen.add(id)
    if (item.preinstalled !== true) throw new FirstPartySeedError(path + "/preinstalled", "every seed package is preinstalled")
    const version = text(item.version, path + "/version")
    const manifest = decodedManifest(item.manifest, path + "/manifest", id, version)
    if (manifest.requires.kernelRevision > kernelRevision) throw new FirstPartySeedError(path, "manifest needs a newer kernel than the seed declares")
    return { id, version, preinstalled: true, manifest, ...zipFields(item, path, SEED_ZIP) }
  })
  return { schema: PREINSTALL_SEED_SCHEMA, releaseVersion: text(raw.releaseVersion, "/releaseVersion"), gitCommit: text(raw.gitCommit, "/gitCommit"), kernelRevision, packages }
}

export function decodeFirstPartyLock(raw: unknown): FirstPartyPluginsLockV1 {
  if (!record(raw) || raw.schema !== FIRST_PARTY_LOCK_SCHEMA) throw new FirstPartySeedError("/schema", `expected ${FIRST_PARTY_LOCK_SCHEMA}`)
  if (!Array.isArray(raw.packages)) throw new FirstPartySeedError("/packages", "expected an array")
  const preinstallSeedSha256 = text(raw.preinstallSeedSha256, "/preinstallSeedSha256")
  if (!HEX64.test(preinstallSeedSha256)) throw new FirstPartySeedError("/preinstallSeedSha256", "expected 64 hex")
  const releaseManifestSha256 = text(raw.releaseManifestSha256, "/releaseManifestSha256")
  if (raw.packages.length > 0 && !HEX64.test(releaseManifestSha256)) throw new FirstPartySeedError("/releaseManifestSha256", "expected 64 hex")
  const packages = raw.packages.map((item, index) => {
    const path = `/packages/${index}`
    if (!record(item)) throw new FirstPartySeedError(path, "expected an object")
    const zip = zipFields(item, path, SEED_ZIP)
    if (!zip.zipRelPath) throw new FirstPartySeedError(path, "every locked package pins its ZIP")
    return { id: text(item.id, path + "/id"), version: text(item.version, path + "/version"), zipRelPath: zip.zipRelPath, zipSha256: zip.zipSha256!, zipBytes: zip.zipBytes! }
  })
  return { schema: FIRST_PARTY_LOCK_SCHEMA, releaseVersion: text(raw.releaseVersion, "/releaseVersion"), gitCommit: text(raw.gitCommit, "/gitCommit"), releaseManifestSha256, preinstallSeedSha256, packages }
}

export function decodeFirstPartyRelease(raw: unknown): FirstPartyReleaseManifestV1 {
  if (!record(raw) || raw.schema !== FIRST_PARTY_RELEASE_SCHEMA) throw new FirstPartySeedError("/schema", `expected ${FIRST_PARTY_RELEASE_SCHEMA}`)
  if (raw.gitRepository !== FIRST_PARTY_RELEASE_REPOSITORY) throw new FirstPartySeedError("/gitRepository", `expected ${FIRST_PARTY_RELEASE_REPOSITORY}`)
  const gitCommit = text(raw.gitCommit, "/gitCommit")
  if (!COMMIT.test(gitCommit)) throw new FirstPartySeedError("/gitCommit", "expected a 40-hex commit")
  if (!Array.isArray(raw.packages)) throw new FirstPartySeedError("/packages", "expected an array")
  const packages = raw.packages.map((item, index): FirstPartyReleasePackageItem => {
    const path = `/packages/${index}`
    if (!record(item)) throw new FirstPartySeedError(path, "expected an object")
    const id = text(item.id, path + "/id")
    const version = text(item.version, path + "/version")
    const manifest = decodedManifest(item.manifest, path + "/manifest", id, version)
    const manifestSha = text(item.manifestSha256Hex, path + "/manifestSha256Hex")
    if (manifestSha !== manifestSha256Hex(manifest)) throw new FirstPartySeedError(path + "/manifestSha256Hex", "differs from the canonical manifest bytes")
    if (typeof item.preinstalled !== "boolean") throw new FirstPartySeedError(path + "/preinstalled", "expected a boolean")
    if (item.distributionSurface !== "catalog-v2" && item.distributionSurface !== "claude-marketplace-only")
      throw new FirstPartySeedError(path + "/distributionSurface", "unknown surface")
    return { id, version, manifest, manifestSha256Hex: manifestSha, preinstalled: item.preinstalled, distributionSurface: item.distributionSurface,
      minKernelRevision: count(item.minKernelRevision, path + "/minKernelRevision"), ...zipFields(item, path, undefined) }
  })
  return { schema: FIRST_PARTY_RELEASE_SCHEMA, releaseVersion: text(raw.releaseVersion, "/releaseVersion"), gitRepository: FIRST_PARTY_RELEASE_REPOSITORY, gitCommit, packages }
}

/** The seed JSON's exact committed bytes: what the lock pins. */
export function seedFileBytes(seed: PreinstallSeedManifestV1) {
  return new TextEncoder().encode(JSON.stringify(seed, null, 2) + "\n")
}

export type SeedFromRelease = { seed: PreinstallSeedManifestV1; seedBytes: Uint8Array; lock: FirstPartyPluginsLockV1; zips: ReadonlyArray<{ relPath: string; bytes: Uint8Array }> }

/**
 * Release → seed + lock + ZIP set. Only `preinstalled` packages published to catalog V2 are seeded; each must carry
 * its ZIP, match its declared bytes and sha256, and need no kernel newer than this app's.
 */
export function seedFromRelease(releaseBytes: Uint8Array, readReleaseFile: (relPath: string) => Uint8Array): SeedFromRelease {
  const release = decodeFirstPartyRelease(JSON.parse(new TextDecoder().decode(releaseBytes)))
  const zips: Array<{ relPath: string; bytes: Uint8Array }> = []
  const packages = release.packages.filter(item => item.preinstalled && item.distributionSurface === "catalog-v2").map((item): PreinstallSeedPackage => {
    if (!item.zipRelPath || !item.zipSha256 || item.zipBytes === undefined) throw new FirstPartySeedError(item.id, "preinstalled package has no ZIP")
    if (item.minKernelRevision > KERNEL_REVISION || item.manifest.requires.kernelRevision > KERNEL_REVISION)
      throw new FirstPartySeedError(item.id, `needs kernel revision ${Math.max(item.minKernelRevision, item.manifest.requires.kernelRevision)}, this app has ${KERNEL_REVISION}`)
    const bytes = readReleaseFile(item.zipRelPath)
    if (bytes.length !== item.zipBytes || "sha256:" + sha256Hex(bytes) !== item.zipSha256) throw new FirstPartySeedError(item.id, "ZIP differs from its declared bytes or sha256")
    const relPath = seedZipRelPath(item.id, item.zipSha256)
    zips.push({ relPath, bytes })
    return { id: item.id, version: item.version, preinstalled: true, manifest: item.manifest, zipRelPath: relPath, zipSha256: item.zipSha256, zipBytes: item.zipBytes }
  })
  const seed: PreinstallSeedManifestV1 = { schema: PREINSTALL_SEED_SCHEMA, releaseVersion: release.releaseVersion, gitCommit: release.gitCommit, kernelRevision: KERNEL_REVISION, packages }
  const seedBytes = seedFileBytes(seed)
  const lock: FirstPartyPluginsLockV1 = {
    schema: FIRST_PARTY_LOCK_SCHEMA, releaseVersion: release.releaseVersion, gitCommit: release.gitCommit,
    releaseManifestSha256: sha256Hex(releaseBytes), preinstallSeedSha256: sha256Hex(seedBytes),
    packages: packages.map(item => ({ id: item.id, version: item.version, zipRelPath: item.zipRelPath!, zipSha256: item.zipSha256!, zipBytes: item.zipBytes! })),
  }
  return { seed, seedBytes, lock, zips }
}

export function readPreinstallSeed(resourcesRoot: string) {
  return decodePreinstallSeed(JSON.parse(readFileSync(join(resourcesRoot, PREINSTALL_SEED_PATH), "utf8")))
}

/**
 * Unpacks one ZIP against its manifest tree: every file present with its declared size and digest, nothing extra.
 * Producer ZIPs omit directories; those are derived from file paths.
 */
export async function packageFilesFromArchive(manifest: PluginPackageV2, bytes: Uint8Array | undefined, platform: TargetPlatform | undefined = hostTargetPlatform()) {
  if (manifest.materialization !== "copy") throw Error("Only copied package trees come from a ZIP")
  // A platform package's ZIP holds the tree installed on that platform: the common tree plus its overlay.
  const tree = installedPackageTree(manifest, platform)
  if (!tree) throw Error("package-platform-unsupported")
  const treeDigest = manifest.platformTrees === undefined ? manifest.treeDigest : pluginTreeDigest(tree)
  const files = new Map<string, Uint8Array>()
  const directories = new Set<string>()
  if (bytes) {
    const extracted = await readPluginPackageArchive(bytes, tree)
    for (const [path, content] of extracted.files) files.set(path, content)
    for (const path of extracted.directories) directories.add(path)
  }
  const extractedTree = tree.filter(node => node.kind === "directory" ? directories.has(node.path) || [...files.keys()].some(path => path.startsWith(node.path + "/")) : files.has(node.path))
  if (extractedTree.length !== tree.length || pluginTreeDigest(extractedTree) !== treeDigest) throw Error("ZIP file set differs from the manifest tree")
  for (const node of tree)
    if (node.kind === "file" && (files.get(node.path)?.length !== node.bytes || "sha256:" + sha256Hex(files.get(node.path)!) !== node.digest))
      throw Error("ZIP entry digest differs from the manifest tree")
  return files
}

/** The seed package's files, from its committed ZIP after a byte-for-byte check. */
export async function seedPackageFiles(resourcesRoot: string, item: PreinstallSeedPackage) {
  if (item.manifest.materialization !== "copy" || item.manifest.tree.some(node => node.kind === "symlink")) throw Error("Seed packages must carry a copied tree")
  let bytes: Uint8Array | undefined
  if (item.zipRelPath) {
    // A plain Uint8Array: zip.js misreads a Node Buffer view ("Split zip file").
    bytes = new Uint8Array(readFileSync(join(resourcesRoot, "catalog-v2", item.zipRelPath)))
    if (bytes.length !== item.zipBytes || "sha256:" + sha256Hex(bytes) !== item.zipSha256) throw Error("Seed ZIP failed integrity verification")
  }
  return packageFilesFromArchive(item.manifest, bytes)
}

/** Offline check (codepuppy-check [7/14]): seed JSON and every ZIP match the lock byte for byte, and nothing else ships. */
export function verifyPreinstallSeedIntegrity(resourcesRoot: string): string[] {
  const problems: string[] = []
  const attempt = <T>(label: string, read: () => T) => { try { return read() } catch (error) { problems.push(`${label}: ${error instanceof Error ? error.message : String(error)}`) } }
  const lock = attempt(FIRST_PARTY_LOCK_PATH, () => decodeFirstPartyLock(JSON.parse(readFileSync(join(resourcesRoot, FIRST_PARTY_LOCK_PATH), "utf8"))))
  const seedBytes = attempt(PREINSTALL_SEED_PATH, () => readFileSync(join(resourcesRoot, PREINSTALL_SEED_PATH)))
  const seed = seedBytes && attempt(PREINSTALL_SEED_PATH, () => decodePreinstallSeed(JSON.parse(new TextDecoder().decode(seedBytes))))
  if (!lock || !seedBytes || !seed) return problems
  if (sha256Hex(seedBytes) !== lock.preinstallSeedSha256) problems.push(`${PREINSTALL_SEED_PATH}: sha256 differs from the lock`)
  if (seed.releaseVersion !== lock.releaseVersion || seed.gitCommit !== lock.gitCommit) problems.push(`${PREINSTALL_SEED_PATH}: release differs from the lock`)
  if (seed.kernelRevision > KERNEL_REVISION) problems.push(`${PREINSTALL_SEED_PATH}: needs kernel revision ${seed.kernelRevision}, this app has ${KERNEL_REVISION}`)
  const locked = new Map(lock.packages.map(item => [item.id, item]))
  if (locked.size !== seed.packages.length) problems.push("seed and lock list different packages")
  for (const item of seed.packages) {
    const pin = locked.get(item.id)
    if (!pin || pin.version !== item.version || pin.zipRelPath !== item.zipRelPath || pin.zipSha256 !== item.zipSha256 || pin.zipBytes !== item.zipBytes) {
      problems.push(`${item.id}: seed entry differs from the lock`)
      continue
    }
    const file = join(resourcesRoot, "catalog-v2", pin.zipRelPath)
    const bytes = attempt(pin.zipRelPath, () => readFileSync(file))
    if (bytes && (bytes.length !== pin.zipBytes || "sha256:" + sha256Hex(bytes) !== pin.zipSha256)) problems.push(`${pin.zipRelPath}: bytes differ from the lock`)
  }
  const zipDir = join(resourcesRoot, "catalog-v2", SEED_ZIP_DIR)
  const expected = new Set(lock.packages.map(item => item.zipRelPath))
  for (const name of existsSync(zipDir) ? readdirSync(zipDir) : [])
    if (!expected.has(`${SEED_ZIP_DIR}/${name}`)) problems.push(`catalog-v2/${SEED_ZIP_DIR}/${name}: not pinned by the lock`)
  return problems
}

const seedIdCache = new Map<string, ReadonlySet<string>>()
/**
 * The seed's package ids (cached per resources root): uninstall records a tombstone for them, and a catalog install of one
 * marks its row preinstalled. An unreadable seed is an empty set; the row's own `preinstalled` flag still applies.
 */
export function seedPackageIds(resourcesRoot: string): ReadonlySet<string> {
  let ids = seedIdCache.get(resourcesRoot)
  if (!ids) {
    try { ids = new Set(readPreinstallSeed(resourcesRoot).packages.map(item => item.id)) }
    catch (error) { console.warn("[first-party] preinstall seed unreadable", error instanceof Error ? error.message : String(error)); ids = new Set() }
    seedIdCache.set(resourcesRoot, ids)
  }
  return ids
}
