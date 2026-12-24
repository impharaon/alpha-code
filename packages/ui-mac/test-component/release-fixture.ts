// A signed desktop release built by the production producer (buildReleaseManifest + signEd25519) over synthetic bytes:
// the arm64 DMG/ZIP and their blockmaps, the channel's Mac feed in electron-builder's latest-mac.yml layout, the SBOM,
// the manifest and its .sig, and a production-shaped trust document carrying the test key. Shared by the release:cut
// local-asset checks and the release:verify probe.
import { createHash, generateKeyPairSync } from "node:crypto"
import {
  FEED_PREFIX,
  RELEASE_TRUST_SCHEMA,
  buildReleaseManifest,
  keyIdOfSpkiDerB64,
  publicKeySpkiDerB64FromPem,
  serializeManifest,
  signEd25519,
  type ArtifactFact,
  type ReleaseChannel,
  type ReleaseManifestV1,
} from "../../../scripts/native-package/release-manifest"
import { MANIFEST_ASSET } from "../scripts/release-verify"

export { MANIFEST_ASSET }

export type ReleaseFixture = {
  files: Map<string, Buffer>
  trust: unknown
  manifest: ReleaseManifestV1
  feedName: string
}

const sha = (algorithm: "sha256" | "sha512", bytes: Buffer, encoding: "hex" | "base64") => createHash(algorithm).update(bytes).digest(encoding)

export function newSigningKey(): string {
  return generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }).toString()
}

export function trustFor(privateKeyPem: string) {
  const publicKey = publicKeySpkiDerB64FromPem(privateKeyPem)
  return {
    schema: RELEASE_TRUST_SCHEMA,
    sequence: 1,
    publishedAt: "2026-11-01T00:00:00.000Z",
    keys: [{ keyId: keyIdOfSpkiDerB64(publicKey), publicKey, status: "active", notBefore: "2026-01-01T00:00:00.000Z" }],
    revokedManifests: [],
  }
}

export function releaseFixture(input: { version: string; repo: string; channel: ReleaseChannel; key?: string }): ReleaseFixture {
  const key = input.key ?? newSigningKey()
  const fact = (filename: string, bytes: Buffer, kind: ArtifactFact["kind"]): ArtifactFact => ({
    filename, platform: "darwin", arch: "arm64", kind, size: bytes.length, sha512: sha("sha512", bytes, "base64"), sha256: sha("sha256", bytes, "hex"),
  })
  const files = new Map<string, Buffer>([
    ["codepuppy-mac-arm64.dmg", Buffer.from(`dmg ${input.version} `.repeat(4096))],
    ["codepuppy-mac-arm64.zip", Buffer.from(`zip ${input.version} `.repeat(2048))],
    ["codepuppy-mac-arm64.dmg.blockmap", Buffer.from("dmg blockmap")],
    ["codepuppy-mac-arm64.zip.blockmap", Buffer.from("zip blockmap")],
    [`codepuppy-${input.version}-sbom.cdx.json`, Buffer.from(JSON.stringify({ bomFormat: "CycloneDX", specVersion: "1.6", components: [{ name: "x" }] }))],
  ])
  const artifacts = [
    fact("codepuppy-mac-arm64.dmg", files.get("codepuppy-mac-arm64.dmg")!, "installer"),
    fact("codepuppy-mac-arm64.zip", files.get("codepuppy-mac-arm64.zip")!, "updater-archive"),
    fact("codepuppy-mac-arm64.dmg.blockmap", files.get("codepuppy-mac-arm64.dmg.blockmap")!, "blockmap"),
    fact("codepuppy-mac-arm64.zip.blockmap", files.get("codepuppy-mac-arm64.zip.blockmap")!, "blockmap"),
  ]
  const zip = artifacts[1]!, dmg = artifacts[0]!
  // electron-builder's latest-mac.yml layout (the updater archive first, then the installer).
  const feedName = `${FEED_PREFIX[input.channel]}-mac.yml`
  const feed = Buffer.from(
    `version: ${input.version}\nfiles:\n  - url: ${zip.filename}\n    sha512: ${zip.sha512}\n    size: ${zip.size}\n  - url: ${dmg.filename}\n    sha512: ${dmg.sha512}\n    size: ${dmg.size}\npath: ${zip.filename}\nsha512: ${zip.sha512}\nreleaseDate: '2026-12-02T00:00:00.000Z'\n`,
  )
  files.set(feedName, feed)
  const sbomName = `codepuppy-${input.version}-sbom.cdx.json`
  const sbom = files.get(sbomName)!
  const built = buildReleaseManifest({
    channel: input.channel,
    version: input.version,
    releaseTag: `v${input.version}`,
    repo: input.repo,
    publishedAt: "2026-12-02T00:00:00.000Z",
    artifacts,
    feeds: [{ filename: feedName, size: feed.length, sha256: sha("sha256", feed, "hex"), doc: { version: input.version, files: [zip, dmg].map((a) => ({ url: a.filename, sha512: a.sha512, size: a.size })) } }],
    macSigning: { signed: true, identity: "Developer ID Application: Beijing yuanyuji (RQX6X6A635)", teamId: "RQX6X6A635", notarized: true, stapled: true },
    windowsFacts: null,
    sbom: { filename: sbomName, size: sbom.length, sha256: sha("sha256", sbom, "hex"), format: "CycloneDX-1.6", componentCount: 1 },
    keyId: keyIdOfSpkiDerB64(publicKeySpkiDerB64FromPem(key)),
    policy: { appleTeamId: "RQX6X6A635", windowsPublisherAllowlist: [], allowUnsignedWindowsManualDownload: false },
  })
  if (!built.ok) throw new Error(`fixture manifest rejected by the producer: ${built.errors.join("; ")}`)
  const bytes = serializeManifest(built.manifest)
  files.set(MANIFEST_ASSET, bytes)
  files.set(`${MANIFEST_ASSET}.sig`, Buffer.from(signEd25519(bytes, key) + "\n"))
  return { files, trust: trustFor(key), manifest: built.manifest, feedName }
}
