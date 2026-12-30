// What of an application is offered: its archive for the updater, its image for people, and the documents that speak of both.
import { generateKeyPairSync } from "node:crypto"
import { mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { basename, join } from "node:path"
import { archiveApplication } from "../native-package/build-candidate"
import { SBOM_FILE, releaseFile } from "../native-package/candidate"
import { TRUST_FILE, artifact, releaseProblems, testTrust, writeRelease } from "../native-package/release"
import type { ReleaseTrustDoc } from "../native-package/release-manifest"
import { macSigning } from "./signatures"
import { ask, type Package, type Tools } from "./steps"

/** Makes the image of `app` in the folder `into`: the application, and beside it the way to where it is put. */
export function makeImage(app: string, into: string, tools: Tools) {
  const [image, content] = [join(into, releaseFile("dmg")), join(into, "content")]
  mkdirSync(content, { recursive: true })
  ask(tools, "copying the application", "cp", "-Rc", app, content)
  symlinkSync("/Applications", join(content, "Applications"))
  ask(tools, `making ${basename(image)}`, "hdiutil", "create", "-quiet", "-volname", basename(app, ".app"), "-srcfolder", content, "-fs", "HFS+", "-format", "ULFO", image)
  rmSync(content, { recursive: true, force: true })
  return image
}

/** A key for one package, which is kept nowhere. */
const throwaway = () => generateKeyPairSync("ed25519").privateKey.export({ type: "pkcs8", format: "pem" }) as string

/**
 * Puts the archive of `app` beside its image, which lies in `into`, and writes the feed, the bill and the manifest of both. The manifest is
 * signed with `privateKey` and has to be one that `trust` takes. Without a key it is signed with a throwaway one, as that of a candidate is.
 */
export async function describe(input: { app: string; into: string; of: Package; publishedAt: string; privateKey?: string; trust: ReleaseTrustDoc }, tools: Tools) {
  const { app, into, of, publishedAt } = input
  const [archive, image] = [join(into, releaseFile("zip")), join(into, releaseFile("dmg"))]
  await archiveApplication(app, archive)
  const privateKey = input.privateKey ?? throwaway()
  const trust = input.privateKey ? input.trust : testTrust(privateKey, publishedAt)
  if (!input.privateKey) writeFileSync(join(into, TRUST_FILE), `${JSON.stringify(trust, null, 2)}\n`)
  const manifest = writeRelease({
    out: into, channel: of.channel, version: of.version, publishedAt, privateKey,
    artifacts: [artifact(image, "darwin", "arm64", "installer"), artifact(archive, "darwin", "arm64", "updater-archive")],
    sbom: readFileSync(join(app, "Contents/Resources", SBOM_FILE), "utf8"),
    macSigning: macSigning(app, tools),
  }, input.trust)
  const problems = releaseProblems(into, trust)
  if (problems.length > 0) throw new Error(`what was written is no release:\n${problems.join("\n")}`)
  return manifest
}
