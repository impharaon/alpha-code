// R-08 (design §4.8, AC-06) release:verify consumer probe, offline: the release is signed by the production producer
// (test-component/release-fixture.ts) and served through the injected fetch in GitHub's release API shape; each arm
// below is a known-bad consumer outcome that must fail with its own release-probe-* code.
import { describe, expect, test } from "bun:test"
import { releaseFixture, newSigningKey, trustFor } from "../../test-component/release-fixture"
import { verifyPublishedRelease } from "../../scripts/release-verify"
import { parseReleaseVersion } from "../../scripts/release-version"
import type { ReleaseChannel } from "../../../../scripts/native-package/release-manifest"

const REPO = "impharaon/alpha-code"

/** Replace one response (a download by URL, or the release API) to model a consumer-side failure. */
type Override = (url: string, call: number) => Response | undefined

function serve(version: string, channel: ReleaseChannel, options: { repo?: string; override?: Override; prerelease?: boolean } = {}) {
  const fixture = releaseFixture({ version, repo: options.repo ?? REPO, channel })
  const tag = `v${version}`
  const calls: string[] = []
  const release = (id = 7, tagName = tag) => ({
    id,
    tag_name: tagName,
    draft: false,
    prerelease: options.prerelease ?? channel !== "prod",
    assets: [...fixture.files.keys()].map((name, index) => ({ id: 100 + index, name, browser_download_url: `https://github.com/${REPO}/releases/download/${tag}/${name}` })),
  })
  const fetch = (async (input: string | URL | Request) => {
    const url = String(input)
    calls.push(url)
    const overridden = options.override?.(url, calls.length)
    if (overridden) return overridden
    if (url.startsWith("https://api.github.com/")) return Response.json(release())
    const name = decodeURIComponent(url.slice(url.lastIndexOf("/") + 1))
    const bytes = fixture.files.get(name)
    if (!bytes) return new Response("not found", { status: 404 })
    // Stream the body in small chunks, as a CDN download would.
    return new Response(new ReadableStream({ start(controller) { for (let i = 0; i < bytes.length; i += 1024) controller.enqueue(bytes.subarray(i, i + 1024)); controller.close() } }))
  }) as typeof globalThis.fetch
  return { fixture, calls, fetch, release }
}

const codeOf = async (work: Promise<unknown>) => {
  try {
    await work
  } catch (error) {
    return (error as { code?: string }).code
  }
  return "passed"
}

describe("release:verify consumer probe", () => {
  test("prod: latest release, manifest signature and fields, latest-mac.yml 200, streamed arm64 DMG 200 with exact bytes and SHA-256", async () => {
    const { fixture, calls, fetch } = serve("0.3.0", "prod")
    const receipt = await verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust, fetch })
    expect(receipt).toMatchObject({ version: "0.3.0", repo: REPO, channel: "prod", releaseTag: "v0.3.0", signature: "verified", keyId: fixture.manifest.keyId })
    expect(receipt.feed).toEqual({ url: `https://github.com/${REPO}/releases/download/v0.3.0/latest-mac.yml`, status: 200 })
    expect(receipt.dmg.url.endsWith("/codepuppy-mac-arm64.dmg")).toBe(true)
    expect(calls.filter((url) => url === `https://api.github.com/repos/${REPO}/releases/latest`)).toHaveLength(2)
  })

  test("beta: reads releases/tags/v<ver> and the beta feed, never the production latest", async () => {
    const { fixture, calls, fetch } = serve("0.3.1-beta.1", "beta")
    const receipt = await verifyPublishedRelease({ version: parseReleaseVersion("0.3.1-beta.1"), repo: REPO, channel: "beta", trust: fixture.trust, fetch })
    expect(receipt.feed.url.endsWith("/beta-mac.yml")).toBe(true)
    expect(calls.some((url) => url.endsWith("/releases/latest"))).toBe(false)
    expect(calls).toContain(`https://api.github.com/repos/${REPO}/releases/tags/v0.3.1-beta.1`)
  })

  test("a DMG whose bytes differ from the manifest ⇒ release-probe-assets", async () => {
    const { fixture, fetch } = serve("0.3.0", "prod", { override: (url) => (url.endsWith("/codepuppy-mac-arm64.dmg") ? new Response(Buffer.from("tampered installer")) : undefined) })
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust, fetch }))).toBe("release-probe-assets")
  })

  test("the DMG download is not 200 ⇒ release-probe-http, and a 404 is not retried", async () => {
    const { fixture, calls, fetch } = serve("0.3.0", "prod", { override: (url) => (url.endsWith("/codepuppy-mac-arm64.dmg") ? new Response("gone", { status: 404 }) : undefined) })
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust, fetch }))).toBe("release-probe-http")
    expect(calls.filter((url) => url.endsWith("/codepuppy-mac-arm64.dmg"))).toHaveLength(1)
  })

  test("a transient 503 on the feed is retried and the probe then passes", async () => {
    let failed = false
    const { fixture, fetch } = serve("0.3.0", "prod", {
      override: (url) => {
        if (!url.endsWith("/latest-mac.yml") || failed) return undefined
        failed = true
        return new Response("busy", { status: 503 })
      },
    })
    await verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust, fetch })
    expect(failed).toBe(true)
  })

  test("a manifest signed by a key the production trust does not carry ⇒ release-probe-signature", async () => {
    const { fetch } = serve("0.3.0", "prod")
    const trust = trustFor(newSigningKey())
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust, fetch }))).toBe("release-probe-signature")
  })

  test("the production latest is another tag ⇒ release-probe-version", async () => {
    const { fixture, fetch, release } = serve("0.3.0", "prod", {})
    const other = (async (input: string | URL | Request) => (String(input).endsWith("/releases/latest") ? Response.json(release(7, "v0.2.9")) : fetch(input))) as typeof globalThis.fetch
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust, fetch: other }))).toBe("release-probe-version")
  })

  test("the latest moves while the probe runs ⇒ release-probe-version", async () => {
    let latest = 0
    const served = serve("0.3.0", "prod", {
      override: (url) => (url.endsWith("/releases/latest") && ++latest === 2 ? Response.json(served.release(8, "v0.3.0")) : undefined),
    })
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: served.fixture.trust, fetch: served.fetch }))).toBe("release-probe-version")
  })

  test("a manifest published for another repository ⇒ release-probe-repository", async () => {
    const { fixture, fetch } = serve("0.3.0", "prod", { repo: "someone/fork" })
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: REPO, channel: "prod", trust: fixture.trust, fetch }))).toBe("release-probe-repository")
  })

  test("a malformed repository is refused before any request", async () => {
    const { fixture, calls, fetch } = serve("0.3.0", "prod")
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.0"), repo: "not a repo", channel: "prod", trust: fixture.trust, fetch }))).toBe("release-probe-repository")
    expect(calls).toEqual([])
  })

  test("a prod probe for a prerelease version ⇒ release-probe-version", async () => {
    const { fixture, fetch } = serve("0.3.1-beta.1", "beta")
    expect(await codeOf(verifyPublishedRelease({ version: parseReleaseVersion("0.3.1-beta.1"), repo: REPO, channel: "prod", trust: fixture.trust, fetch }))).toBe("release-probe-version")
  })
})
