// The release documents of a native candidate: the signed `ReleaseManifestV1` and the feed that `electron-updater` reads. Their
// rules are the shipping desktop's own (`scripts/native-package/release-manifest.ts`), so a consumer of today reads both.
import { createHash } from "node:crypto"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { basename, join } from "node:path"
import { parse, serialize } from "./latest-yml"
import {
  APPLE_TEAM_ID,
  DEFAULT_RELEASE_REPO,
  FEED_PREFIX,
  MANIFEST_ASSET,
  RELEASE_TRUST_SCHEMA,
  WINDOWS_PUBLISHER_ALLOWLIST,
  buildReleaseManifest,
  keyIdOfSpkiDerB64,
  parseUpdaterFeed,
  publicKeySpkiDerB64FromPem,
  serializeManifest,
  sha256Hex,
  signEd25519,
  verifyReleaseManifestBytes,
  type ArtifactFact,
  type ArtifactKind,
  type ArtifactPlatform,
  type MacSigningFacts,
  type ReleaseTrustDoc,
  type WindowsSigningFactsDoc,
} from "./release-manifest"
import { SBOM_FILE, type Channel } from "./candidate"

export const MANIFEST_FILE = MANIFEST_ASSET
export const TRUST_FILE = "test-trust.json"
/** Where the evidence of a verified candidate lies in its folder, and the documents it speaks of. */
export const EVIDENCE_FILE = "g10-evidence.json"
/** What became of a released client that updated itself to the candidate (`verify-upgrade.ts`). */
export const UPGRADE_FILE = "upgrade-evidence.json"
export const SAMPLES = "release"

export const feedName = (channel: Channel, platform: ArtifactPlatform) => `${FEED_PREFIX[channel]}${platform === "darwin" ? "-mac" : ""}.yml`

/** What the bytes at `path` are, as the manifest and the feed name them. */
export function artifact(path: string, platform: ArtifactPlatform, arch: "arm64" | "x64", kind: ArtifactKind): ArtifactFact {
  const bytes = readFileSync(path)
  const sha512 = createHash("sha512").update(bytes).digest("base64")
  return { filename: basename(path), platform, arch, kind, size: bytes.length, sha512, sha256: sha256Hex(bytes) }
}

/** The feed of one platform: everything it can be updated with. */
export function updaterFeed(input: { version: string; releaseDate: string; artifacts: readonly ArtifactFact[] }) {
  const files = input.artifacts.filter((entry) => entry.kind !== "blockmap")
  return serialize({ version: input.version, releaseDate: input.releaseDate, files: files.map(({ filename: url, sha512, size }) => ({ url, sha512, size })) })
}

/** The last release of the client the native one takes the place of. Nothing that is not newer reaches whoever has it. */
export const RELEASED_VERSION = "0.3.10"
/** As the updater orders versions: a word after a hyphen comes before the plain one, and its numbers count as numbers. */
const isNewer = (offered: string, installed: string) => Bun.semver.order(offered, installed) === 1

/**
 * Why a client that reads feeds with `electron-updater` could not update itself with this one. `installed` is the version such a
 * client has: it takes nothing that is not newer.
 */
export function feedBridgeProblems(input: { feed: string; platform: ArtifactPlatform; artifacts: readonly ArtifactFact[]; installed?: string }): string[] {
  const { version, files, releaseDate } = parse(input.feed)
  const problems: string[] = []
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) problems.push(`the feed version is "${version}"`)
  else if (input.installed && !isNewer(version, input.installed)) problems.push(`${version} is not newer than the installed ${input.installed}`)
  if (!Number.isFinite(Date.parse(releaseDate))) problems.push("the feed has no release date")
  // Squirrel.Mac installs from the archive only, and picks the one of its architecture by name.
  const installs = files.filter(({ url }) => (input.platform === "darwin" ? /arm64.*\.zip$/ : /\.exe$/).test(url))
  if (installs.length !== 1) problems.push(`the feed offers ${installs.length} files a ${input.platform} client installs`)
  for (const file of files) {
    const known = input.artifacts.find((entry) => entry.filename === file.url && entry.platform === input.platform)
    if (!known) problems.push(`${file.url} is no artifact of this release`)
    else if (known.sha512 !== file.sha512 || known.size !== file.size) problems.push(`${file.url} is not the file the feed describes`)
  }
  return problems
}

export interface ReleaseInput {
  out: string
  channel: Channel
  version: string
  /** Of the commit the candidate was built from. */
  publishedAt: string
  artifacts: readonly ArtifactFact[]
  sbom: string
  macSigning: MacSigningFacts | null
  windowsFacts?: WindowsSigningFactsDoc
  /** PKCS#8 PEM of an ed25519 key. */
  privateKey: string
}

/** The trust the clients out there take. No candidate is signed with a key of it. */
export const publishedTrust = () => JSON.parse(readFileSync(join(import.meta.dirname, "../../docs/contracts/desktop-release-manifest.trust.json"), "utf8")) as ReleaseTrustDoc

/**
 * Writes feeds, SBOM, manifest and signature into `out`, or throws the reasons why this is no release. What is signed with a key of
 * `published` reaches users, so Apple has to know the application. Any other key makes a candidate, and its manifest says that nobody
 * signed the application.
 */
export function writeRelease(input: ReleaseInput, published = publishedTrust()) {
  const keyId = keyIdOfSpkiDerB64(publicKeySpkiDerB64FromPem(input.privateKey))
  mkdirSync(input.out, { recursive: true })
  const write = (file: string, text: string | Buffer) => {
    writeFileSync(join(input.out, file), text)
    return { filename: file, size: Buffer.byteLength(text), sha256: sha256Hex(text) }
  }
  const platforms = [...new Set(input.artifacts.map((entry) => entry.platform))]
  const feeds = platforms.map((platform) => {
    const artifacts = input.artifacts.filter((entry) => entry.platform === platform)
    const feed = updaterFeed({ version: input.version, releaseDate: input.publishedAt, artifacts })
    const problems = feedBridgeProblems({ feed, platform, artifacts, installed: RELEASED_VERSION })
    if (problems.length > 0) throw new Error(problems.join("\n"))
    return { ...write(feedName(input.channel, platform), feed), doc: parseUpdaterFeed(feed) }
  })
  const components = (JSON.parse(input.sbom) as { components: unknown[] }).components
  const built = buildReleaseManifest({
    channel: input.channel,
    version: input.version,
    releaseTag: `v${input.version}`,
    repo: DEFAULT_RELEASE_REPO,
    publishedAt: input.publishedAt,
    artifacts: [...input.artifacts],
    feeds,
    macSigning: input.macSigning,
    windowsFacts: input.windowsFacts ?? null,
    sbom: { ...write(SBOM_FILE, input.sbom), format: "CycloneDX-1.6", componentCount: components.length },
    keyId,
    policy: {
      appleTeamId: APPLE_TEAM_ID, windowsPublisherAllowlist: WINDOWS_PUBLISHER_ALLOWLIST, allowUnsignedWindowsManualDownload: false,
      unsignedMacCandidate: !published.keys.some((key) => key.keyId === keyId),
    },
  })
  if (!built.ok) throw new Error(built.errors.join("\n"))
  const bytes = serializeManifest(built.manifest)
  write(MANIFEST_FILE, bytes)
  write(`${MANIFEST_FILE}.sig`, `${signEd25519(bytes, input.privateKey)}\n`)
  return built.manifest
}

/** The trust document of a key made for a test. It is no part of the published one. */
export function testTrust(privateKey: string, notBefore: string): ReleaseTrustDoc {
  const publicKey = publicKeySpkiDerB64FromPem(privateKey)
  const key = { keyId: keyIdOfSpkiDerB64(publicKey), publicKey, status: "active" as const, notBefore }
  return { schema: RELEASE_TRUST_SCHEMA, sequence: 1, publishedAt: notBefore, keys: [key], revokedManifests: [] }
}

/** Why the release in `out` is not one that `trust` vouches for, byte by byte. */
export function releaseProblems(out: string, trust: unknown, now = new Date()): string[] {
  const read = (file: string) => readFileSync(join(out, file))
  const checked = verifyReleaseManifestBytes(read(MANIFEST_FILE), read(`${MANIFEST_FILE}.sig`).toString("utf8"), trust, now)
  if (!checked.ok) return [checked.error]
  const { artifacts, updater, sbom } = checked.manifest
  const problems = [...artifacts, ...updater.feeds, sbom].flatMap((file) => {
    const bytes = read(file.filename)
    return bytes.length === file.size && sha256Hex(bytes) === file.sha256 ? [] : [`${file.filename} is not the file the manifest names`]
  })
  for (const feed of updater.feeds) {
    const platform = feed.filename.endsWith("-mac.yml") ? "darwin" : "win32"
    problems.push(...feedBridgeProblems({ feed: read(feed.filename).toString("utf8"), platform, artifacts, installed: RELEASED_VERSION }))
  }
  return problems
}
