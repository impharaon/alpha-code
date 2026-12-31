#!/usr/bin/env bun
// The fourth step of a release: takes the finished files as a user gets them, and says whether they are the package that was signed.
//
//   bun scripts/native-release/verify.ts --release <the folder `sign` was given>
//
// Nothing is unpacked before the manifest vouches for every file, and before the source lies there that is offered with them. Then the archive
// is unpacked and the image is opened, where no window shows it, and the application in each has to be the notarized one, file by file, with
// its version, build and commit, its signatures and its ticket. No program of it is started.
import { mkdirSync, readFileSync, readdirSync } from "node:fs"
import { join } from "node:path"
import { parseArgs } from "node:util"
import { RUNTIME_MANIFEST, SBOM_FILE, appBundle, engineDirectory, releaseFile, versionProblems } from "../native-package/candidate"
import { MANIFEST_FILE, TRUST_FILE, publishedTrust, releaseProblems } from "../native-package/release"
import type { ReleaseManifestV1 } from "../native-package/release-manifest"
import type { RuntimeManifest } from "../native-package/sbom"
import { ticketProblems } from "./notarize"
import { SOURCES, sourceArchives } from "./offered"
import { macSigning, signatureProblems } from "./signatures"
import { FOLDERS, TOOLS, ask, before, carryOut, digestOf, latest, releaseFolder, type ReleaseRecord, type Tools } from "./steps"

/** Why the application at `app` is not the one `notarized` speaks of, or not what `manifest` says of it. */
function applicationProblems(app: string, notarized: ReleaseRecord, manifest: ReleaseManifestV1, tools: Tools): string[] {
  const read = (file: string) => readFileSync(file, "utf8")
  const runtime = JSON.parse(read(join(engineDirectory(app), RUNTIME_MANIFEST))) as RuntimeManifest
  const bill = JSON.parse(read(join(app, "Contents/Resources", SBOM_FILE))).metadata.component.version as string
  const whole = tools.run("codesign", "--verify", "--deep", "--strict", app)
  const said = macSigning(app, tools)
  return [
    ...(digestOf(app) === notarized.facts.bundleSha256 ? [] : ["it is not, file by file, the application that was notarized"]),
    ...versionProblems(notarized.version, { plist: read(join(app, "Contents/Info.plist")), runtimeManifest: runtime.version, bill, releaseManifest: manifest.version }),
    ...(runtime.buildId === notarized.buildId ? [] : [`it is the build ${runtime.buildId}, and ${notarized.buildId} was signed`]),
    ...(runtime.sourceCommit === notarized.commit ? [] : [`it was built from ${runtime.sourceCommit}, and what was signed from ${notarized.commit}`]),
    ...(whole.exitCode === 0 ? [] : [`its signature does not hold: ${whole.err.trim()}`]),
    ...signatureProblems(app, notarized.channel, notarized.identity, tools),
    ...manifest.artifacts.filter(({ signing }) => !Bun.deepEquals(signing, { type: "apple", ...said })).map(({ filename }) => `the manifest says something else of the signature in ${filename} than macOS`),
  ]
}

export async function verify({ release }: { release: string }, tools: Tools = TOOLS, trust = publishedTrust(), sources = SOURCES) {
  const records = before(release, "verify")
  const given = latest(records)
  const notarized = records.find((record) => record.step === "notarize") ?? given
  const [packed, name] = [join(release, FOLDERS.pack), appBundle(given.channel)]
  return carryOut(release, "verify", given, given.output, tools, async (into, facts) => {
    const refused = [...releaseProblems(packed, given.dryRun ? JSON.parse(readFileSync(join(packed, TRUST_FILE), "utf8")) : trust), ...sourceArchives(release, sources).problems]
    if (refused.length > 0) return refused
    const manifest = JSON.parse(readFileSync(join(packed, MANIFEST_FILE), "utf8")) as ReleaseManifestV1
    const [unpacked, opened, image] = [join(into, "archive"), join(into, "image"), join(packed, releaseFile("dmg"))]
    for (const folder of [unpacked, opened]) mkdirSync(folder)
    ask(tools, "unpacking the archive", "ditto", "-x", "-k", join(packed, releaseFile("zip")), unpacked)
    ask(tools, "opening the image", "hdiutil", "attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", opened, image)
    try {
      const problems = ([["the archive", unpacked, [name]], ["the image", opened, ["Applications", name]]] as const).flatMap(([where, folder, expected]) => {
        // What the file system of an image keeps for itself begins with a dot.
        const found = readdirSync(folder).filter((entry) => !entry.startsWith(".")).sort()
        if (found.join() !== [...expected].sort().join()) return [`${where} holds ${found.join(", ") || "nothing"}, and has to hold ${expected.join(", ")}`]
        return applicationProblems(join(folder, name), notarized, manifest, tools).map((problem) => `${where}: ${problem}`)
      })
      if (!given.dryRun) problems.push(...ticketProblems(join(opened, name), image, tools))
      Object.assign(facts, {
        version: manifest.version, buildId: given.buildId, commit: given.commit, bundleSha256: notarized.facts.bundleSha256, keyId: manifest.keyId,
        artifacts: manifest.artifacts.map(({ filename, size, sha256, signing }) => ({ filename, size, sha256, signing })),
      })
      return problems
    } finally {
      // macOS looks at a new volume itself and says it is busy then. Nothing can be written to it, so it is closed all the same.
      if (tools.run("hdiutil", "detach", "-quiet", opened).exitCode !== 0) ask(tools, "closing the image", "hdiutil", "detach", "-force", "-quiet", opened)
    }
  })
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { release: { type: "string" } } })
  console.log(JSON.stringify(await verify({ release: releaseFolder(values.release) }), null, 2))
}
