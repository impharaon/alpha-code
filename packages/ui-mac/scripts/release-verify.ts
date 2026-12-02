#!/usr/bin/env bun
// R-08 (design §4.8, AC-06): read-only consumer probe of a published desktop release.
//
//   bun run release:verify <ver> [--repo impharaon/alpha-code] [--channel prod]
//
// prod reads the repository's latest release (non-draft, non-prerelease, tag v<ver>); dev/beta read releases/tags/v<ver>
// and never touch the production latest. The manifest and its .sig are downloaded from that release's assets and
// verified as raw bytes against the production trust (docs/contracts/desktop-release-manifest.trust.json); version,
// repo, releaseTag and channel are then checked field by field. The Mac feed (FEED_PREFIX[channel]-mac.yml) and the
// arm64 DMG it declares must each come back 200 after redirects, and the DMG is streamed to check exact bytes and
// SHA-256. Nothing is written anywhere; a failure after publication reports "published, consumer check failed".
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { resolve } from "node:path"
import { parseArgs } from "node:util"
import {
  FEED_PREFIX,
  RELEASE_CHANNELS,
  parseUpdaterFeed,
  sha256Hex,
  verifyReleaseManifestBytes,
  type ReleaseChannel,
  type ReleaseManifestV1,
} from "../src/main/release-manifest"
import { ReleaseError, assertReleaseVersionChannel, parseReleaseVersion, type ReleaseVersion } from "./release-version"

export const MANIFEST_ASSET = "codepuppy-release-manifest.json"
export const DEFAULT_RELEASE_REPO = "impharaon/alpha-code"
const GITHUB_REPO = /^[A-Za-z0-9-]+\/[A-Za-z0-9._-]+$/
const TRANSIENT_ATTEMPTS = 3

export type PublishedReleaseReceipt = {
  version: ReleaseVersion
  repo: string
  channel: ReleaseChannel
  releaseTag: string
  manifestSha256: string
  keyId: string
  signature: "verified"
  feed: { url: string; status: 200 }
  dmg: { url: string; status: 200 }
}

type GitHubRelease = {
  id: number
  tag_name: string
  draft: boolean
  prerelease: boolean
  assets: { id: number; name: string; browser_download_url: string }[]
}

export async function verifyPublishedRelease(input: {
  version: ReleaseVersion
  repo: string
  channel: ReleaseChannel
  trust: unknown
  fetch: typeof globalThis.fetch
}): Promise<PublishedReleaseReceipt> {
  const { version, repo, channel } = input
  assertReleaseRepo(repo, "release-probe-repository")
  if (!RELEASE_CHANNELS.includes(channel)) throw new ReleaseError("release-probe-channel", `unknown channel: ${JSON.stringify(channel)}`)
  try {
    assertReleaseVersionChannel(version, channel)
  } catch (error) {
    throw new ReleaseError("release-probe-version", (error as Error).message)
  }
  const tag = `v${version}`
  const releaseUrl = `https://api.github.com/repos/${repo}/releases/${channel === "prod" ? "latest" : `tags/${tag}`}`
  const get = (url: string) => fetchOk(input.fetch, url)

  const release = await readRelease(get, releaseUrl)
  if (release.tag_name !== tag || release.draft || (channel === "prod" && release.prerelease))
    throw new ReleaseError(
      "release-probe-version",
      `${releaseUrl} is ${release.tag_name}${release.draft ? " (draft)" : ""}${release.prerelease ? " (prerelease)" : ""}, expected published ${tag}`,
    )
  const assetUrl = (name: string) => {
    const matches = release.assets.filter((asset) => asset.name === name)
    if (matches.length !== 1)
      throw new ReleaseError("release-probe-assets", `release ${tag} has ${matches.length} assets named ${name} (expected exactly 1)`)
    return matches[0]!.browser_download_url
  }

  const manifestBytes = Buffer.from(await (await get(assetUrl(MANIFEST_ASSET))).arrayBuffer())
  const signature = (await (await get(assetUrl(`${MANIFEST_ASSET}.sig`))).text()).trim()
  const verified = verifyReleaseManifestBytes(manifestBytes, signature, input.trust)
  if (!verified.ok) throw new ReleaseError("release-probe-signature", `manifest ${tag}: ${verified.error}`)
  const manifest = verified.manifest
  // The verifier's result is a type assertion over signed bytes; each field the consumer relies on is checked here.
  if (manifest.version !== version || manifest.releaseTag !== tag)
    throw new ReleaseError("release-probe-version", `manifest declares ${manifest.version} / ${manifest.releaseTag}, expected ${version} / ${tag}`)
  if (manifest.repo !== repo) throw new ReleaseError("release-probe-repository", `manifest declares repo ${manifest.repo}, expected ${repo}`)
  if (manifest.channel !== channel) throw new ReleaseError("release-probe-channel", `manifest declares channel ${manifest.channel}, expected ${channel}`)

  const feedName = `${FEED_PREFIX[channel]}-mac.yml`
  const declaredFeed = manifest.updater.feeds.find((feed) => feed.filename === feedName)
  if (!declaredFeed) throw new ReleaseError("release-probe-assets", `manifest declares no ${feedName}`)
  const feedUrl = assetUrl(feedName)
  const feedBytes = Buffer.from(await (await get(feedUrl)).arrayBuffer())
  if (feedBytes.length !== declaredFeed.size || sha256Hex(feedBytes) !== declaredFeed.sha256)
    throw new ReleaseError("release-probe-assets", `${feedName}: ${feedBytes.length} bytes / sha256 ${sha256Hex(feedBytes)} do not match the manifest`)
  const feedProblem = macFeedMismatch(manifest, feedName, feedBytes.toString("utf8"))
  if (feedProblem) throw new ReleaseError(feedProblem.version ? "release-probe-version" : "release-probe-assets", feedProblem.detail)

  const dmg = arm64Dmg(manifest)
  if (!dmg) throw new ReleaseError("release-probe-assets", `manifest declares no arm64 DMG`)
  const dmgUrl = assetUrl(dmg.filename)
  const streamed = await streamDigest(await get(dmgUrl))
  if (streamed.bytes !== dmg.size || streamed.sha256 !== dmg.sha256)
    throw new ReleaseError("release-probe-assets", `${dmg.filename}: downloaded ${streamed.bytes} bytes / sha256 ${streamed.sha256}, manifest declares ${dmg.size} / ${dmg.sha256}`)

  // The probe saw one release from start to end: prod's latest still points at the tag, a test release is unchanged.
  const after = await readRelease(get, releaseUrl)
  const identity = (r: GitHubRelease) => JSON.stringify([r.id, r.tag_name, r.assets.map((asset) => [asset.id, asset.name]).sort()])
  if (identity(after) !== identity(release))
    throw new ReleaseError("release-probe-version", `${releaseUrl} changed while it was being verified (now ${after.tag_name})`)

  return {
    version,
    repo,
    channel,
    releaseTag: tag,
    manifestSha256: sha256Hex(manifestBytes),
    keyId: manifest.keyId,
    signature: "verified",
    feed: { url: feedUrl, status: 200 },
    dmg: { url: dmgUrl, status: 200 },
  }
}

export function assertReleaseRepo(repo: string, code: string) {
  if (!GITHUB_REPO.test(repo)) throw new ReleaseError(code, `repository must be owner/name: ${JSON.stringify(repo)}`)
}

/** The Mac feed must name exactly the manifest's Mac installer/updater files (url, sha512, size) at the manifest's version. */
export function macFeedMismatch(manifest: ReleaseManifestV1, feedName: string, feedText: string): { version: boolean; detail: string } | undefined {
  const feed = parseUpdaterFeed(feedText)
  if (feed.version !== manifest.version) return { version: true, detail: `${feedName} declares ${feed.version}, expected ${manifest.version}` }
  const feedSet = feed.files.map((file) => `${file.url} ${file.sha512} ${file.size}`).sort()
  const manifestSet = manifest.artifacts
    .filter((artifact) => artifact.platform === "darwin" && artifact.kind !== "blockmap")
    .map((artifact) => `${artifact.filename} ${artifact.sha512} ${artifact.size}`)
    .sort()
  if (JSON.stringify(feedSet) !== JSON.stringify(manifestSet))
    return { version: false, detail: `${feedName} files ${JSON.stringify(feedSet)} differ from the manifest's Mac artifacts ${JSON.stringify(manifestSet)}` }
}

export function arm64Dmg(manifest: ReleaseManifestV1) {
  return manifest.artifacts.find((artifact) => artifact.platform === "darwin" && artifact.arch === "arm64" && artifact.kind === "installer" && artifact.filename.endsWith(".dmg"))
}

async function readRelease(get: (url: string) => Promise<Response>, url: string): Promise<GitHubRelease> {
  const body = (await (await get(url)).json()) as Partial<GitHubRelease>
  if (typeof body.id !== "number" || typeof body.tag_name !== "string" || !Array.isArray(body.assets))
    throw new ReleaseError("release-probe-version", `${url} did not return a GitHub release`)
  return body as GitHubRelease
}

/** GET following redirects; the final response must be HTTPS and exactly 200. Only network errors and 5xx are retried. */
async function fetchOk(fetchImpl: typeof globalThis.fetch, url: string): Promise<Response> {
  for (let attempt = 1; ; attempt++) {
    let response: Response
    try {
      response = await fetchImpl(url, {
        redirect: "follow",
        headers: { accept: url.startsWith("https://api.github.com/") ? "application/vnd.github+json" : "*/*", "user-agent": "codepuppy-release-verify" },
      })
    } catch (error) {
      if (attempt < TRANSIENT_ATTEMPTS) continue
      throw new ReleaseError("release-probe-http", `GET ${url}: ${error instanceof Error ? error.message : String(error)}`)
    }
    if (response.status >= 500 && attempt < TRANSIENT_ATTEMPTS) continue
    if (response.url && !response.url.startsWith("https://"))
      throw new ReleaseError("release-probe-http", `GET ${url} redirected to non-HTTPS ${response.url}`)
    if (response.status !== 200) throw new ReleaseError("release-probe-http", `GET ${url}: HTTP ${response.status} (expected 200)`)
    return response
  }
}

async function streamDigest(response: Response): Promise<{ bytes: number; sha256: string }> {
  if (!response.body) throw new ReleaseError("release-probe-http", `${response.url} returned no body`)
  const hash = createHash("sha256")
  let bytes = 0
  const reader = response.body.getReader()
  for (;;) {
    const chunk = await reader.read()
    if (chunk.done) break
    bytes += chunk.value.byteLength
    hash.update(chunk.value)
  }
  return { bytes, sha256: hash.digest("hex") }
}

/** Shared CLI shape for release:cut and release:verify: `<ver> [--repo owner/name] [--channel dev|beta|prod]`. */
export function parseReleaseCli(argv: string[]): { version: ReleaseVersion; repo: string; channel: ReleaseChannel } {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: { repo: { type: "string", default: DEFAULT_RELEASE_REPO }, channel: { type: "string", default: "prod" } },
  })
  if (positionals.length !== 1) throw new ReleaseError("release-version-invalid", "expected exactly one <version> argument")
  const channel = values.channel as ReleaseChannel
  if (!RELEASE_CHANNELS.includes(channel)) throw new ReleaseError("release-version-channel", `--channel must be dev | beta | prod`)
  return { version: parseReleaseVersion(positionals[0]!), repo: values.repo!, channel }
}

/** Print the receipt as JSON, or the failure code and message, and exit accordingly. */
export async function runReleaseCli(name: string, work: () => Promise<unknown>) {
  try {
    console.log(JSON.stringify(await work(), null, 2))
  } catch (error) {
    const code = error instanceof ReleaseError ? error.code : "release-unexpected"
    console.error(`[${name}] ${code}: ${error instanceof Error ? error.message : String(error)}`)
    process.exit(1)
  }
}

if (import.meta.main)
  await runReleaseCli("release:verify", async () => {
    const cli = parseReleaseCli(process.argv.slice(2))
    const trust = JSON.parse(readFileSync(resolve(import.meta.dir, "../../../docs/contracts/desktop-release-manifest.trust.json"), "utf8"))
    return verifyPublishedRelease({ ...cli, trust, fetch: globalThis.fetch })
  })
