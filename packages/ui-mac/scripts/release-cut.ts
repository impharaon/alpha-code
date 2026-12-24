#!/usr/bin/env bun
// R-08 (design §4.8, AC-06): `bun run release:cut <ver> [--repo impharaon/alpha-code] [--channel prod]`.
//
// Builds a signed, notarized Mac candidate from origin/alpha in a worktree this command owns
// (`scripts/worktree-bootstrap.sh <ownedName> --detach --base origin/alpha`), never in the developer's checkout, and
// stops at verified local artifacts: it prints the exact `gh release create` (publication) and `release:verify`
// (verification) commands and runs neither — no release, no tag push, no production feed is touched here.
//
// Chain (cwd = the detached checkout's packages/ui-mac, every step argv, first non-zero stops):
//   prepared? (verifyReleasePreparation) → clean-tree [bun run build → package:mac --publish never] → stapler validate /
//   spctl / codesign --verify --deep --strict → release-manifest.ts produce → local assets against the manifest and the
//   production trust → copy into this release's ignored artifact directory and re-hash → ReleaseCutReceipt.
// The build source is frozen (CODEPUPPY_RELEASE_SOURCE_COMMIT), so beforePack and manifest produce check one commit.
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { homedir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { FEED_PREFIX, verifyReleaseManifestBytes, type ReleaseChannel } from "../../../scripts/native-package/release-manifest"
import { packagedApp, run, withCleanTree } from "./packaging-gate"
import { verifyReleasePreparation } from "./release-prep"
import { RELEASE_SOURCE_COMMIT_ENV, assertReleaseSource } from "./release-source"
import { ReleaseError, assertReleaseVersionChannel, parseReleaseVersion, type ReleaseVersion } from "./release-version"
import { MANIFEST_ASSET, arm64Dmg, assertReleaseRepo, macFeedMismatch, parseReleaseCli, runReleaseCli } from "./release-verify"

export type ReleaseCommand = {
  cwd: string
  executable: string
  args: readonly string[]
  /** Non-secret overrides only; keys travel as paths. */
  env: Readonly<Record<string, string>>
}

export type ReleaseCutReceipt = {
  version: ReleaseVersion
  repo: string
  channel: ReleaseChannel
  sourceCommit: string
  artifactDirectory: string
  assets: readonly { name: string; sha256: string; bytes: number }[]
  status: "local-artifacts-verified"
  /** Printed, never executed. */
  publication: ReleaseCommand
  /** Run by the authorized publisher after a successful publication. */
  verification: ReleaseCommand
}

const MANIFEST_KEY = join(homedir(), ".codepuppy-signing", "release-manifest-ed25519.pem")
const TRUST = "docs/contracts/desktop-release-manifest.trust.json"
const RECEIPT = "release-cut-receipt.json"

export async function cutDesktopRelease(input: { repoRoot: string; version: string; repo: string; channel: ReleaseChannel }): Promise<ReleaseCutReceipt> {
  const version = parseReleaseVersion(input.version)
  const { repo, channel } = input
  assertReleaseRepo(repo, "release-repository-invalid")
  assertReleaseVersionChannel(version, channel)
  const git = (cwd: string, ...args: string[]) => {
    const result = spawnSync("git", args, { cwd, encoding: "utf8" })
    if (result.status !== 0) throw new ReleaseError("release-source-git", `git ${args.join(" ")}: ${result.stderr.trim()}`)
    return result.stdout.trim()
  }

  git(input.repoRoot, "fetch", "origin", "alpha")
  // The owned checkout is named for the trunk commit it builds: a rerun after origin/alpha advanced (say, once the
  // release:prep change merged) gets a fresh checkout instead of reusing a stale, unprepared one; a rerun at the same
  // commit reuses it and, once sealed, returns the verified artifacts.
  const targetCommit = git(input.repoRoot, "rev-parse", "origin/alpha^{commit}")
  const ownedName = releaseOwnedName({ channel, version, targetCommit, repo })
  const bootstrap = spawnSync("bash", ["scripts/worktree-bootstrap.sh", ownedName, "--detach", "--base", targetCommit], { cwd: input.repoRoot, stdio: "inherit" })
  if (bootstrap.status !== 0) throw new ReleaseError("release-source-bootstrap", `worktree-bootstrap.sh ${ownedName} exited ${bootstrap.status ?? bootstrap.signal}`)
  const mainCheckout = dirname(resolve(input.repoRoot, git(input.repoRoot, "rev-parse", "--path-format=absolute", "--git-common-dir")))
  const worktree = join(mainCheckout, ".worktrees", ownedName)
  const ui = join(worktree, "packages/ui-mac")
  const sourceCommit = git(worktree, "rev-parse", "HEAD")
  if (sourceCommit !== targetCommit)
    throw new ReleaseError("release-source-changed", `${worktree} is at ${sourceCommit}, not the origin/alpha commit ${targetCommit} it is named for`)
  const dirty = git(worktree, "status", "--porcelain", "--untracked-files=all")
  if (dirty) throw new ReleaseError("release-source-dirty", `bootstrap left ${worktree} modified (install or native prepare changed tracked files):\n${dirty}`)
  // Every channel, dev included (beforePack and manifest produce skip dev): the source is clean, frozen and on trunk.
  assertReleaseSource(worktree, sourceCommit)
  await verifyReleasePreparation({ repoRoot: worktree, version })

  const artifactDirectory = join(input.repoRoot, "artifacts", "release", ownedName)
  const sealed = readSealedReceipt(artifactDirectory, { version, repo, channel, sourceCommit })
  if (sealed) return sealed

  const env: NodeJS.ProcessEnv = {
    ...process.env,
    ALPHA_ENV: "prod",
    OPENCODE_CHANNEL: channel,
    CODEPUPPY_TARGET_ARCH: "arm64",
    CODEPUPPY_SIGN: "1",
    [RELEASE_SOURCE_COMMIT_ENV]: sourceCommit,
  }
  const step = (argv: string[]) => {
    try {
      run(ui, argv, env)
    } catch (error) {
      throw new ReleaseError("release-cut-step", error instanceof Error ? error.message : String(error))
    }
  }
  rmSync(join(ui, "dist"), { recursive: true, force: true }) // this release's output only, never an earlier run's files
  try {
    withCleanTree(ui, () => {
      run(ui, ["bun", "run", "build"], env)
      run(ui, ["bun", "run", "package:mac", "--publish", "never"], env)
    })
  } catch (error) {
    throw new ReleaseError("release-cut-step", error instanceof Error ? error.message : String(error))
  }
  assertReleaseSource(worktree, sourceCommit) // the build and package steps left the frozen source untouched
  const app = packagedApp(ui)
  if (!app) throw new ReleaseError("release-assets-incomplete", "package:mac produced no .app under dist/")
  step(["xcrun", "stapler", "validate", app])
  step(["spctl", "-a", "-vvv", "-t", "install", app])
  step(["codesign", "--verify", "--deep", "--strict", app])
  step(["bun", "scripts/release-manifest.ts", "produce", "--channel", channel, "--dist", "dist", "--repo", repo, "--key", MANIFEST_KEY])

  const trust = JSON.parse(readFileSync(join(worktree, TRUST), "utf8"))
  const names = verifiedAssetNames(join(ui, "dist"), { version, repo, channel, trust })
  rmSync(artifactDirectory, { recursive: true, force: true })
  mkdirSync(artifactDirectory, { recursive: true })
  for (const name of names) copyFileSync(join(ui, "dist", name), join(artifactDirectory, name))
  const assets = names.map((name) => ({ name, ...fileDigest(join(artifactDirectory, name)) }))
  for (const asset of assets) {
    const original = fileDigest(join(ui, "dist", asset.name))
    if (original.sha256 !== asset.sha256 || original.bytes !== asset.bytes)
      throw new ReleaseError("release-assets-incomplete", `${asset.name} changed while it was copied to ${artifactDirectory}`)
  }
  const receipt = releaseCutReceipt({ repoRoot: input.repoRoot, version, repo, channel, sourceCommit, artifactDirectory, assets })
  writeFileSync(join(artifactDirectory, RECEIPT), JSON.stringify(receipt, null, 2) + "\n")
  return receipt
}

/** The owned checkout and artifact directory of one cut: channel, version, the trunk commit it builds, repository. */
export function releaseOwnedName(input: { channel: ReleaseChannel; version: ReleaseVersion; targetCommit: string; repo: string }): string {
  if (!/^[0-9a-f]{40}$/.test(input.targetCommit)) throw new ReleaseError("release-source-git", `origin/alpha resolved to ${JSON.stringify(input.targetCommit)}, not a commit`)
  return `release-${input.channel}-${input.version}-${input.targetCommit.slice(0, 12)}-${input.repo}`.replace(/[^A-Za-z0-9._-]/g, "-")
}

/**
 * The local release set from the manifest and the actual bytes: arm64 DMG and ZIP, the channel's Mac feed, the manifest
 * and its .sig, and every declared blockmap and SBOM; each checked for presence, size and SHA-256, the manifest against
 * the production trust and its version / releaseTag / repo / channel, the feed against the manifest.
 */
export function verifiedAssetNames(dist: string, expected: { version: ReleaseVersion; repo: string; channel: ReleaseChannel; trust: unknown }): string[] {
  const missing = (detail: string) => new ReleaseError("release-assets-incomplete", detail)
  const read = (name: string) => {
    if (!existsSync(join(dist, name))) throw missing(`${name} is missing from ${dist}`)
    return readFileSync(join(dist, name))
  }
  const manifestBytes = read(MANIFEST_ASSET)
  const verified = verifyReleaseManifestBytes(manifestBytes, read(`${MANIFEST_ASSET}.sig`).toString("utf8").trim(), expected.trust)
  if (!verified.ok) throw missing(`${MANIFEST_ASSET}: ${verified.error}`)
  const manifest = verified.manifest
  const tag = `v${expected.version}`
  if (manifest.version !== expected.version || manifest.releaseTag !== tag || manifest.repo !== expected.repo || manifest.channel !== expected.channel)
    throw missing(`${MANIFEST_ASSET} declares ${manifest.version} / ${manifest.releaseTag} / ${manifest.repo} / ${manifest.channel}, expected ${expected.version} / ${tag} / ${expected.repo} / ${expected.channel}`)
  const feedName = `${FEED_PREFIX[expected.channel]}-mac.yml`
  const zip = manifest.artifacts.find((artifact) => artifact.platform === "darwin" && artifact.arch === "arm64" && artifact.kind === "updater-archive")
  if (!arm64Dmg(manifest) || !zip) throw missing(`${MANIFEST_ASSET} does not declare both the arm64 DMG and ZIP`)
  const feed = manifest.updater.feeds.find((entry) => entry.filename === feedName)
  if (!feed) throw missing(`${MANIFEST_ASSET} declares no ${feedName}`)
  const declared = [
    ...manifest.artifacts.map((artifact) => ({ name: artifact.filename, bytes: artifact.size, sha256: artifact.sha256 })),
    ...manifest.updater.feeds.map((entry) => ({ name: entry.filename, bytes: entry.size, sha256: entry.sha256 })),
    { name: manifest.sbom.filename, bytes: manifest.sbom.size, sha256: manifest.sbom.sha256 },
  ]
  for (const entry of declared) {
    const bytes = read(entry.name)
    if (bytes.length !== entry.bytes || sha256(bytes) !== entry.sha256)
      throw missing(`${entry.name}: ${bytes.length} bytes / sha256 ${sha256(bytes)}, manifest declares ${entry.bytes} / ${entry.sha256}`)
  }
  const feedProblem = macFeedMismatch(manifest, feedName, read(feedName).toString("utf8"))
  if (feedProblem) throw missing(feedProblem.detail)
  return [...declared.map((entry) => entry.name), MANIFEST_ASSET, `${MANIFEST_ASSET}.sig`]
}

/** The exact commands this cut hands over: prod publishes as latest, every other channel as a prerelease that is not latest. */
export function releaseCutReceipt(input: {
  repoRoot: string
  version: ReleaseVersion
  repo: string
  channel: ReleaseChannel
  sourceCommit: string
  artifactDirectory: string
  assets: ReleaseCutReceipt["assets"]
}): ReleaseCutReceipt {
  assertReleaseVersionChannel(input.version, input.channel)
  const tag = `v${input.version}`
  return {
    version: input.version,
    repo: input.repo,
    channel: input.channel,
    sourceCommit: input.sourceCommit,
    artifactDirectory: input.artifactDirectory,
    assets: input.assets,
    status: "local-artifacts-verified",
    publication: {
      cwd: input.artifactDirectory,
      executable: "gh",
      args: [
        "release", "create", tag,
        ...input.assets.map((asset) => join(input.artifactDirectory, asset.name)),
        "--repo", input.repo, "--target", input.sourceCommit, "--title", tag, "--generate-notes",
        ...(input.channel === "prod" ? ["--latest"] : ["--prerelease", "--latest=false"]),
      ],
      env: {},
    },
    verification: {
      cwd: input.repoRoot,
      executable: "bun",
      args: ["run", "release:verify", input.version, "--repo", input.repo, "--channel", input.channel],
      env: {},
    },
  }
}

/** Same (repo, channel, version, sourceCommit) with every sealed asset still matching: return it instead of re-signing. */
function readSealedReceipt(artifactDirectory: string, identity: { version: string; repo: string; channel: string; sourceCommit: string }) {
  const file = join(artifactDirectory, RECEIPT)
  if (!existsSync(file)) return
  const receipt = JSON.parse(readFileSync(file, "utf8")) as ReleaseCutReceipt
  if (receipt.version !== identity.version || receipt.repo !== identity.repo || receipt.channel !== identity.channel || receipt.sourceCommit !== identity.sourceCommit)
    return
  for (const asset of receipt.assets) {
    const path = join(artifactDirectory, asset.name)
    if (!existsSync(path)) return
    const actual = fileDigest(path)
    if (actual.sha256 !== asset.sha256 || actual.bytes !== asset.bytes) return
  }
  return receipt
}

function sha256(bytes: Buffer) {
  return createHash("sha256").update(bytes).digest("hex")
}

function fileDigest(path: string) {
  const bytes = readFileSync(path)
  return { sha256: sha256(bytes), bytes: bytes.length }
}

if (import.meta.main)
  await runReleaseCli("release:cut", async () => {
    const cli = parseReleaseCli(process.argv.slice(2))
    return cutDesktopRelease({ repoRoot: resolve(import.meta.dir, "../../.."), ...cli })
  })
