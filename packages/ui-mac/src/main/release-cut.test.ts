// R-08 (design §4.8, AC-06) release:cut's last two stages, offline: the local release set is checked against a manifest
// signed by the production producer (test-component/release-fixture.ts), and the handed-over commands are exact argv.
// The signed build itself needs Apple credentials and runs only in a real cut.
import { afterEach, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync, unlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { releaseFixture, MANIFEST_ASSET } from "../../test-component/release-fixture"
import { releaseCutReceipt, releaseOwnedName, verifiedAssetNames } from "../../scripts/release-cut"
import { parseReleaseVersion } from "../../scripts/release-version"

const REPO = "impharaon/alpha-code"
const dirs: string[] = []
afterEach(() => dirs.splice(0).forEach((dir) => rmSync(dir, { recursive: true, force: true })))

function dist(version: string, channel: "prod" | "beta") {
  const fixture = releaseFixture({ version, repo: REPO, channel })
  const dir = mkdtempSync(join(tmpdir(), "release-cut-dist-"))
  dirs.push(dir)
  for (const [name, bytes] of fixture.files) writeFileSync(join(dir, name), bytes)
  writeFileSync(join(dir, "codepuppy-mac-arm64-0.2.9-stale.dmg"), "an earlier run's file") // never picked up by a glob
  return { dir, fixture }
}

const codeOf = (work: () => unknown) => {
  try {
    work()
  } catch (error) {
    return (error as { code?: string }).code
  }
  return "passed"
}

describe("release:cut local release set", () => {
  test("lists exactly the manifest's assets, feed, SBOM, manifest and .sig", () => {
    const { dir, fixture } = dist("0.3.0", "prod")
    const names = verifiedAssetNames(dir, { version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust })
    expect(names.sort()).toEqual([...fixture.files.keys()].sort())
  })

  for (const missing of ["codepuppy-mac-arm64.zip.blockmap", "latest-mac.yml", `${MANIFEST_ASSET}.sig`, "codepuppy-0.3.0-sbom.cdx.json"])
    test(`missing ${missing} ⇒ release-assets-incomplete`, () => {
      const { dir, fixture } = dist("0.3.0", "prod")
      unlinkSync(join(dir, missing))
      expect(codeOf(() => verifiedAssetNames(dir, { version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust }))).toBe("release-assets-incomplete")
    })

  test("a DMG rewritten after the manifest was produced ⇒ release-assets-incomplete", () => {
    const { dir, fixture } = dist("0.3.0", "prod")
    writeFileSync(join(dir, "codepuppy-mac-arm64.dmg"), "rewritten after signing")
    expect(codeOf(() => verifiedAssetNames(dir, { version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust }))).toBe("release-assets-incomplete")
  })

  test("a manifest for another version or channel ⇒ release-assets-incomplete", () => {
    const { dir, fixture } = dist("0.3.0", "prod")
    expect(codeOf(() => verifiedAssetNames(dir, { version: parseReleaseVersion("0.3.1"), repo: REPO, channel: "prod", trust: fixture.trust }))).toBe("release-assets-incomplete")
    expect(codeOf(() => verifiedAssetNames(dir, { version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "beta", trust: fixture.trust }))).toBe("release-assets-incomplete")
  })
})

describe("release:cut handed-over commands", () => {
  const assets = [{ name: "codepuppy-mac-arm64.dmg", sha256: "a".repeat(64), bytes: 1 }, { name: MANIFEST_ASSET, sha256: "b".repeat(64), bytes: 2 }]
  const base = { repoRoot: "/repo", repo: REPO, sourceCommit: "c".repeat(40), artifactDirectory: "/repo/artifacts/release/x", assets }

  test("prod: gh release create with every verified asset, the frozen source, --latest; verify with the same repo/channel", () => {
    const receipt = releaseCutReceipt({ ...base, version: parseReleaseVersion("0.3.0"), channel: "prod" })
    expect(receipt.status).toBe("local-artifacts-verified")
    expect(receipt.publication).toEqual({
      cwd: "/repo/artifacts/release/x",
      executable: "gh",
      args: ["release", "create", "v0.3.0", "/repo/artifacts/release/x/codepuppy-mac-arm64.dmg", `/repo/artifacts/release/x/${MANIFEST_ASSET}`,
        "--repo", REPO, "--target", "c".repeat(40), "--title", "v0.3.0", "--generate-notes", "--latest"],
      env: {},
    })
    expect(receipt.verification).toEqual({ cwd: "/repo", executable: "bun", args: ["run", "release:verify", "0.3.0", "--repo", REPO, "--channel", "prod"], env: {} })
  })

  test("beta: a prerelease that is never the latest", () => {
    const receipt = releaseCutReceipt({ ...base, version: parseReleaseVersion("0.3.1-beta.1"), channel: "beta" })
    expect(receipt.publication.args.slice(-2)).toEqual(["--prerelease", "--latest=false"])
    expect(receipt.publication.args).not.toContain("--latest")
  })

  test("a prerelease version on prod ⇒ release-version-channel before any command exists", () => {
    expect(codeOf(() => releaseCutReceipt({ ...base, version: parseReleaseVersion("0.3.1-beta.1"), channel: "prod" }))).toBe("release-version-channel")
  })
})

describe("release:cut owned checkout name", () => {
  const base = { channel: "prod" as const, version: parseReleaseVersion("0.3.0"), repo: REPO }
  test("same trunk commit ⇒ same checkout (a rerun reuses it and its sealed artifacts)", () => {
    const at = { ...base, targetCommit: "a".repeat(40) }
    expect(releaseOwnedName(at)).toBe(releaseOwnedName(at))
    expect(releaseOwnedName(at)).toBe(`release-prod-0.3.0-${"a".repeat(12)}-impharaon-alpha-code`)
  })
  test("origin/alpha advanced (e.g. release:prep merged) ⇒ a fresh checkout, never the stale one", () => {
    expect(releaseOwnedName({ ...base, targetCommit: "a".repeat(40) })).not.toBe(releaseOwnedName({ ...base, targetCommit: "b".repeat(40) }))
  })
  test("a target that is not a full commit id is refused", () => {
    expect(codeOf(() => releaseOwnedName({ ...base, targetCommit: "origin/alpha" }))).toBe("release-source-git")
  })
})
