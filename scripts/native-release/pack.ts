#!/usr/bin/env bun
// The third step of a release: takes the archive and the image of the notarized application and writes the documents the clients out there read.
//
//   CODEPUPPY_RELEASE_MANIFEST_KEY=<path> bun scripts/native-release/pack.ts --release <the folder `sign` was given>
//
// `<folder>/packed` is what is published: the archive, the image as Apple knows it, the feed of 0.3.10 (`latest-mac.yml`), the bill, the
// manifest and its signature. The key has to be one the clients trust (`docs/contracts/desktop-release-manifest.trust.json`), and what is
// signed with one has to be notarized and to carry its ticket (R6 in `release-manifest.ts`). A dry run takes a key of its own.
import { copyFileSync, readFileSync, readdirSync } from "node:fs"
import { join } from "node:path"
import { parseArgs } from "node:util"
import { appBundle, releaseFile } from "../native-package/candidate"
import { publishedTrust } from "../native-package/release"
import { describe } from "./offered"
import { FOLDERS, TOOLS, before, carryOut, latest, named, releaseFolder, type Tools } from "./steps"

/** `key` says where the key is, and is asked only when it is needed. */
export async function pack({ release, key }: { release: string; key: () => string }, tools: Tools = TOOLS, trust = publishedTrust()) {
  const records = before(release, "pack")
  const given = latest(records)
  const privateKey = given.dryRun ? undefined : readFileSync(key(), "utf8")
  return carryOut(release, "pack", given, given.output, tools, async (into, facts) => {
    const from = join(release, FOLDERS.notarize)
    for (const extension of ["dmg", "zip"] as const) copyFileSync(join(from, "release", releaseFile(extension)), join(into, releaseFile(extension)))
    const publishedAt = String(records[0].facts.publishedAt)
    const manifest = describe({ app: join(from, appBundle(given.channel)), into, of: given, publishedAt, privateKey, trust }, tools)
    Object.assign(facts, { keyId: manifest.keyId, bundleSha256: given.facts.bundleSha256, files: readdirSync(into).sort() })
    return []
  })
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { release: { type: "string" } } })
  const key = () => named("CODEPUPPY_RELEASE_MANIFEST_KEY", "the file with the key the manifest is signed with")
  console.log(JSON.stringify(await pack({ release: releaseFolder(values.release), key }), null, 2))
}
