// R-08 (DESIGN-desktop-build-and-delivery-tiers §4.8): the desktop release version — its one source of truth, the copies
// that must follow it, and the strict version parser shared by release:prep / release:cut / release:verify.
//
// The shipped version lives only in packages/ui-mac/package.json (the root package's upstream version does not move with
// the desktop). Copies: every alpha-code consumer pin's `consumer_version`, and bun.lock's packages/ui-mac workspace entry
// (written by `bun install`, never by hand). `#1255` (shipped-version-propagation.test.ts) and release:prep read the same
// enumeration below, so a new pin is covered by both without anyone remembering to add it.
import { existsSync, readFileSync, readdirSync } from "node:fs"
import { join, relative } from "node:path"

/** One failure class per stage; the CLIs print `code` and exit non-zero. */
export class ReleaseError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message)
    this.name = "ReleaseError"
  }
}

export type ReleaseVersion = string & { readonly __releaseVersion: unique symbol }

// SemVer 2.0.0 (semver.org): no leading "v", no implicit zero padding, numeric identifiers without leading zeros,
// optional prerelease and build metadata.
const NUMERIC = "0|[1-9]\\d*"
const PRERELEASE_ID = `(?:${NUMERIC}|\\d*[a-zA-Z-][0-9a-zA-Z-]*)`
const SEMVER = new RegExp(
  `^(${NUMERIC})\\.(${NUMERIC})\\.(${NUMERIC})(?:-(${PRERELEASE_ID}(?:\\.${PRERELEASE_ID})*))?(?:\\+([0-9a-zA-Z-]+(?:\\.[0-9a-zA-Z-]+)*))?$`,
)

export function parseReleaseVersion(text: string): ReleaseVersion {
  if (!SEMVER.test(text))
    throw new ReleaseError("release-version-invalid", `not a SemVer 2.0.0 version (no leading v, no implicit zeros): ${JSON.stringify(text)}`)
  return text as ReleaseVersion
}

export function isPrerelease(version: ReleaseVersion): boolean {
  return SEMVER.exec(version)![4] !== undefined
}

/** A prod release is a stable version; a prerelease never becomes the production latest. */
export function assertReleaseVersionChannel(version: ReleaseVersion, channel: string) {
  if (channel === "prod" && isPrerelease(version))
    throw new ReleaseError("release-version-channel", `prerelease ${version} cannot be released on the prod channel`)
}

/** The shipped version's only source of truth. */
export const SHIPPED_VERSION_FILE = "packages/ui-mac/package.json"

/** alpha's own consumer-pin fixtures (vendored producer files are pinned by hash elsewhere, not listed here). */
export const CONSUMER_PIN_DIR = "packages/codepuppy-contracts-consumer/fixtures/consumers"

/**
 * bun.lock's packages/ui-mac workspace version. The lockfile is not JSON and is not reparsed here: one anchor that must
 * match exactly once, otherwise the shape changed and the measurement is refused rather than judged green.
 */
const LOCK_UI_MAC_VERSION = /"packages\/ui-mac"\s*:\s*\{\s*"name"\s*:\s*"ui-mac"\s*,\s*"version"\s*:\s*"([^"]*)"/g

export type VersionSite = {
  /** Repository-relative path and the field inside it. */
  where: string
  /** The version that field declares today. */
  declared: string
  /** How to fix a drift (bun.lock is written by bun, never by hand). */
  howToFix: string
}

export function shippedVersion(root: string): string {
  const pkg = JSON.parse(readFileSync(join(root, SHIPPED_VERSION_FILE), "utf8"))
  if (typeof pkg.version !== "string" || pkg.version.length === 0) {
    throw new Error(`${SHIPPED_VERSION_FILE} 没有可用的 version —— 出货版本真源坏了,本闸无法测量`)
  }
  return pkg.version
}

/** Every *.json under the consumer-pin directory (repository-relative, sorted). */
export function consumerPinFiles(root: string): string[] {
  const base = join(root, CONSUMER_PIN_DIR)
  if (!existsSync(base)) throw new Error(`consumer-pin 目录不存在:${CONSUMER_PIN_DIR} —— 本闸无法测量`)
  const found: string[] = []
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name)
      if (entry.isDirectory()) walk(full)
      else if (entry.name.endsWith(".json")) found.push(relative(root, full))
    }
  }
  walk(base)
  return found.sort()
}

/** Every copy of the shipped version. Default-deny: an unrecognised pin shape throws instead of slipping out. */
export function versionSites(root: string): VersionSite[] {
  const sites: VersionSite[] = []

  for (const path of consumerPinFiles(root)) {
    const pin = JSON.parse(readFileSync(join(root, path), "utf8"))
    if (pin.consumer !== "alpha-code") {
      throw new Error(`${path} 的 consumer 不是 "alpha-code"(实为 ${JSON.stringify(pin.consumer)}) —— 本闸只知道怎么给 alpha-code 的 pin 定版本,遇到新消费方请先决定它钉谁的版本`)
    }
    if (typeof pin.consumer_version !== "string" || pin.consumer_version.length === 0) {
      throw new Error(`${path} 缺少 consumer_version —— consumer-pin 夹具必须声明它钉住的出货版本(alpha-platform 的 cutover gate 读这一格)`)
    }
    sites.push({
      where: `${path}  →  consumer_version`,
      declared: pin.consumer_version,
      howToFix: `把 ${path} 的 "consumer_version" 改成出货版本`,
    })
  }

  const lock = readFileSync(join(root, "bun.lock"), "utf8")
  LOCK_UI_MAC_VERSION.lastIndex = 0
  const lockMatches = [...lock.matchAll(LOCK_UI_MAC_VERSION)]
  if (lockMatches.length !== 1) {
    throw new Error(`bun.lock 里 "packages/ui-mac" 工作区的 version 锚命中 ${lockMatches.length} 次(应为 1)—— lockfile 形状变了,本闸这次量不出来,请先修本闸再判绿`)
  }
  sites.push({
    where: 'bun.lock  →  workspaces["packages/ui-mac"].version',
    declared: lockMatches[0]![1]!,
    howToFix: "在仓根跑一次 `bun install`,让 bun 自己把 lockfile 写回(禁止手改 lockfile)",
  })

  return sites
}

/** The copies that disagree with the shipped version; empty = no drift. */
export function driftingSites(root: string): VersionSite[] {
  const shipped = shippedVersion(root)
  return versionSites(root).filter((site) => site.declared !== shipped)
}
