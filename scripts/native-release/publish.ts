#!/usr/bin/env bun
// The last step of a release: shows what would be uploaded and where, and with `--go` uploads it as a draft nobody sees.
//
//   bun scripts/native-release/publish.ts --release <the folder `sign` was given> [--go]
//
// Without `--go` it asks nobody anything and writes nothing. With it every file is read back from GitHub and compared by its digest. The source
// that a licence wants beside the application goes along, and nothing is uploaded without it. It has no way to make a release public: whoever
// may decide that is told the command.
import { mkdirSync, readFileSync, readdirSync } from "node:fs"
import { join } from "node:path"
import { parseArgs } from "node:util"
import { MANIFEST_FILE } from "../native-package/release"
import { sha256Hex, type ReleaseManifestV1 } from "../native-package/release-manifest"
import { SOURCES, sourceArchives } from "./offered"
import { FOLDERS, TOOLS, ask, before, carryOut, latest, releaseFolder, type ReleaseRecord, type Tools } from "./steps"

/** What is uploaded, and what keeps it from being a release. */
export function plan(release: string, given: ReleaseRecord, sources = SOURCES) {
  const packed = join(release, FOLDERS.pack)
  const manifest = JSON.parse(readFileSync(join(packed, MANIFEST_FILE), "utf8")) as ReleaseManifestV1
  const names = [...manifest.artifacts.map((file) => file.filename), ...manifest.updater.feeds.map((file) => file.filename), manifest.sbom.filename, MANIFEST_FILE, `${MANIFEST_FILE}.sig`]
  const beside = sourceArchives(release, sources)
  const files = [...names.map((name) => ({ name, path: join(packed, name) })), ...(beside.problems.length > 0 ? [] : beside.files)].map((file) => {
    const bytes = readFileSync(file.path)
    return { ...file, bytes: bytes.length, sha256: sha256Hex(bytes) }
  })
  const signing = manifest.artifacts.map((file) => file.signing).filter((signing) => signing.type === "apple")
  const missing = [
    ...(given.dryRun ? ["it is a dry run: signed ad hoc, and its manifest with a throwaway key no client trusts"] : []),
    ...(signing.every(({ signed }) => signed) ? [] : ["no Developer ID signed it"]),
    ...(signing.every(({ notarized, stapled }) => notarized && stapled) ? [] : ["Apple did not notarize it, or it carries no ticket"]),
    ...beside.problems,
  ]
  const make = given.channel === "prod" ? ["--latest"] : ["--prerelease", "--latest=false"]
  const to = ["--repo", manifest.repo]
  return {
    tag: manifest.releaseTag, repo: manifest.repo, files, missing,
    create: ["release", "create", manifest.releaseTag, ...to, "--draft", "--target", given.commit, "--title", manifest.releaseTag, "--generate-notes"],
    /** For whoever may make it public, and for the check that comes after. */
    afterwards: [
      ["gh", "release", "edit", manifest.releaseTag, ...to, "--draft=false", ...make].join(" "),
      `bun run release:verify ${manifest.version} --repo ${manifest.repo} --channel ${given.channel}`,
    ],
  }
}

/** What GitHub says of a release. `targetCommitish` is what it was made with, the commit its tag will name (`create` in `plan`). */
interface Seen {
  isDraft: boolean
  targetCommitish: string
}

export async function publish({ release, go }: { release: string; go: boolean }, tools: Tools = TOOLS, sources = SOURCES) {
  const given = latest(before(release, "publish"))
  const { tag, repo, files, missing, create, afterwards } = plan(release, given, sources)
  tools.say(`${tag} of ${repo}, a draft, from ${given.commit}, signed by ${given.identity}:`)
  for (const file of files) tools.say(`  ${file.name}  ${file.bytes} bytes  sha256 ${file.sha256}`)
  for (const what of missing) tools.say(`missing: ${what}`)
  if (!go) return void tools.say("nothing was uploaded; --go uploads it as a draft")
  if (missing.length > 0) throw new Error(`nothing was uploaded:\n${missing.join("\n")}`)

  const record = await carryOut(release, "publish", given, given.output, tools, async (into, facts) => {
    // What an upload that was broken off left is a draft too. One of this commit is filled again. One of another commit keeps its notes and
    // the commit its tag will name, whatever is put into it, so it is left alone, and so is a release somebody can see.
    const look = ["release", "view", tag, "--repo", repo, "--json", "isDraft,targetCommitish"]
    const seen = tools.run("gh", ...look)
    if (seen.exitCode !== 0 && !/release not found/i.test(seen.err)) return [`GitHub does not say whether there is a ${tag}: ${seen.err.trim()}`]
    const there = seen.exitCode === 0 ? (JSON.parse(seen.out) as Seen) : undefined
    if (there && !there.isDraft) return [`${tag} is public already`]
    if (there && there.targetCommitish !== given.commit) return [`there is a draft ${tag} already, of ${there.targetCommitish}, and this package is of ${given.commit}. Nothing was uploaded. Whoever knows that nobody needs that draft removes it with
  gh release delete ${tag} --repo ${repo}`]
    if (!there) ask(tools, `making the draft ${tag}`, "gh", ...create)
    ask(tools, `uploading to ${tag}`, "gh", "release", "upload", tag, ...files.map((file) => file.path), "--repo", repo, "--clobber")

    const back = join(into, "back")
    mkdirSync(back)
    ask(tools, `reading ${tag} back`, "gh", "release", "download", tag, "--repo", repo, "--dir", back)
    const found = Object.fromEntries(readdirSync(back).map((name) => [name, sha256Hex(readFileSync(join(back, name)))]))
    const { isDraft, targetCommitish } = JSON.parse(ask(tools, `looking at ${tag}`, "gh", ...look)) as Seen
    Object.assign(facts, { tag, repo, isDraft, targetCommitish, found, afterwards })
    return [
      ...files.filter((file) => found[file.name] !== file.sha256).map((file) => `${file.name} came back as ${found[file.name] ?? "nothing"}, and is ${file.sha256}`),
      ...Object.keys(found).filter((name) => !files.some((file) => file.name === name)).map((name) => `the draft holds ${name}, which is no file of this release`),
      ...(isDraft ? [] : [`${tag} is no draft`]),
      ...(targetCommitish === given.commit ? [] : [`${tag} is of ${targetCommitish}, and the package of ${given.commit}`]),
    ]
  })
  tools.say(`${tag} is a draft. Making it public is a decision of its own:`)
  for (const line of afterwards) tools.say(`  ${line}`)
  return record
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { release: { type: "string" }, go: { type: "boolean", default: false } } })
  await publish({ release: releaseFolder(values.release), go: values.go })
}
