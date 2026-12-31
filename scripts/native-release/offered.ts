// What of an application is offered: its archive for the updater, its image for people, the documents that speak of both, and the source that a
// licence wants beside them.
import { generateKeyPairSync } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs"
import { basename, dirname, join } from "node:path"
import { archiveApplication } from "../native-package/build-candidate"
import { bundleFiles } from "../native-package/bundle-files"
import { SBOM_FILE, bundleDigest, executable, releaseFile } from "../native-package/candidate"
import type { Candidate } from "../native-package/detached"
import { WITH_SOURCE, type SourceArchive } from "../native-package/notices"
import { TRUST_FILE, artifact, publishedTrust, releaseProblems, testTrust, writeRelease } from "../native-package/release"
import { sha256Hex, type ReleaseTrustDoc } from "../native-package/release-manifest"
import { macSigning } from "./signatures"
import { ask, type Package, type Tools } from "./steps"

/** The archives with the source of what is under the LGPL. The notice says that they lie beside the application. */
export const SOURCES = WITH_SOURCE.flatMap(({ archives = [] }) => archives)

/** Where each of `wanted` has to lie in the folder `release`, in which no step writes there, and how one is fetched that is missing or another. */
export function sourceArchives(release: string, wanted: readonly SourceArchive[]) {
  const files = wanted.map(({ file }) => ({ name: file, path: join(release, "sources", file) }))
  const problems = wanted.flatMap(({ from, sha256 }, at) => {
    const { name, path } = files[at]!
    const found = existsSync(path) && sha256Hex(readFileSync(path))
    if (found === sha256) return []
    return [`${name}, the source that a licence wants beside the application, ${found ? `is ${found} in ${path}, and has to be ${sha256}` : `is not at ${path}`}. This fetches it:
  curl -fL --create-dirs -o "${path}" ${from}`]
  })
  return { files, problems }
}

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
 * Writes the feed, the bill and the manifest of the archive and the image of `app`, which lie in `into`. The manifest is signed with
 * `privateKey` and has to be one that `trust` takes. Without a key it is signed with a throwaway one, as that of a candidate is.
 */
export function describe(input: { app: string; into: string; of: Package; publishedAt: string; privateKey?: string; trust: ReleaseTrustDoc }, tools: Tools) {
  const { app, into, of, publishedAt } = input
  const [archive, image] = [join(into, releaseFile("zip")), join(into, releaseFile("dmg"))]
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

/**
 * Makes a candidate of `app`, whose image lies in the folder `release` beside it: the archive and the documents of both, under a throwaway
 * key, and what `candidate.json` said of the one it `was`, with what it is now. So all that tries a candidate
 * (`scripts/native-package/verify-*.ts`) tries this one.
 */
export async function asCandidate({ app, was, of, publishedAt }: { app: string; was: Candidate; of: Package; publishedAt: string }, tools: Tools) {
  const beside = join(dirname(app), "release")
  await archiveApplication(app, join(beside, releaseFile("zip")))
  const { sbom, keyId } = describe({ app, into: beside, of, publishedAt, trust: publishedTrust() }, tools)
  const files = bundleFiles(app)
  const candidate = {
    ...was,
    desktopBytes: statSync(executable(app)).size,
    bundleBytes: files.reduce((sum, file) => sum + file.bytes.length, 0),
    files: files.length,
    bundleSha256: bundleDigest(files),
    sbom: { components: sbom.componentCount, sha256: sbom.sha256 },
    manifest: { keyId, testKey: true },
    macSigning: macSigning(app, tools),
  }
  writeFileSync(join(dirname(app), "candidate.json"), `${JSON.stringify(candidate, null, 2)}\n`)
  return candidate
}
