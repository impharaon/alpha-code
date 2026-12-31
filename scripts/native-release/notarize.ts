#!/usr/bin/env bun
// The second step of a release: asks Apple to notarize the signed application and its image, and puts the tickets on both.
//
//   APPLE_API_KEY=<path> APPLE_API_KEY_ID=<id> APPLE_API_ISSUER=<id> \
//     bun scripts/native-release/notarize.ts --release <the folder `sign` was given>
//
// The image is made here and not by `pack`: it has to hold the application with its ticket, and Apple has to see it as well. Apple drops a
// submission without a word now and then: it is in progress for hours, and then nobody knows it. So an unknown one, and one without an
// answer for an hour, is sent again, the same file, twice at most. What was sent and what became of it stands in the record either way.
// A dry run makes the image and asks nothing of Apple. `<folder>/notarized` is a candidate again, as `signed` is one: what is tried there is
// the application with its ticket, in the very archive and image that are published.
import { createHash } from "node:crypto"
import { readFileSync, rmSync } from "node:fs"
import { basename, join } from "node:path"
import { parseArgs } from "node:util"
import { archiveApplication } from "../native-package/build-candidate"
import { appBundle } from "../native-package/candidate"
import type { Candidate } from "../native-package/detached"
import { asCandidate, makeImage } from "./offered"
import { macSigning } from "./signatures"
import { AD_HOC, FOLDERS, TOOLS, ask, before, carryOut, latest, named, releaseFolder, type Said, type Tools } from "./steps"

const MINUTE = 60_000
/** How long one submission is waited for, how often it is asked for, and how often one file is sent in all. */
export const [PATIENCE, ASKED_EVERY, SENT_AT_MOST] = [60 * MINUTE, MINUTE / 2, 3]
/** The ticket of what was accepted is there a little later than the answer. */
const TICKET_TRIES = 5

export interface Submission {
  file: string
  sha256: string
  id: string
  at: string
  status: string
  minutes: number
}

const UNKNOWN = "unknown to Apple"
/** What Apple says of a submission. It is not over as long as there is no answer: a line that was down for a moment says nothing of it. */
function statusOf({ out, err }: Said): string {
  if (/does not exist or does not belong to your team/i.test(`${out}\n${err}`)) return UNKNOWN
  try {
    return JSON.parse(out).status ?? "no answer"
  } catch {
    return "no answer"
  }
}

/** Has Apple notarize `file`, under the account `key` names. Everything that is sent goes into `sent`. Throws why it was not accepted. */
export async function accepted(file: string, key: readonly string[], sent: Submission[], tools: Tools) {
  const own: Submission[] = []
  while (own.length < SENT_AT_MOST) {
    const taken = ask(tools, `sending ${basename(file)} to Apple`, "xcrun", "notarytool", "submit", file, ...key, "--no-wait", "--no-s3-acceleration", "--output-format", "json")
    const began = tools.now()
    const submission: Submission = {
      file: basename(file), sha256: createHash("sha256").update(readFileSync(file)).digest("hex"),
      id: JSON.parse(taken).id, at: new Date(began).toISOString(), status: "In Progress", minutes: 0,
    }
    own.push(submission)
    sent.push(submission)
    const isOver = () => ["Accepted", "Invalid", "Rejected", UNKNOWN].includes(submission.status)
    while (!isOver() && tools.now() - began < PATIENCE) {
      await tools.sleep(ASKED_EVERY)
      submission.status = statusOf(tools.run("xcrun", "notarytool", "info", submission.id, ...key, "--output-format", "json"))
      submission.minutes = Math.round((tools.now() - began) / MINUTE)
      tools.say(`${submission.file} (${submission.id}): ${submission.status}, after ${submission.minutes} minutes`)
    }
    if (submission.status === "Accepted") return
    if (submission.status === "Invalid" || submission.status === "Rejected") {
      const { out } = tools.run("xcrun", "notarytool", "log", submission.id, ...key)
      throw new Error(`Apple does not accept ${submission.file} (${submission.id}): ${out.trim().slice(-4_000)}`)
    }
  }
  throw new Error(`Apple gave no answer to ${basename(file)}: ${own.map(({ id, status, minutes }) => `${id} was ${status} after ${minutes} minutes`).join("; ")}. It was not sent again`)
}

/** Puts the ticket of what was accepted on `path`. */
async function staple(path: string, tools: Tools) {
  for (let tried = 1; ; tried++) {
    const { exitCode, out, err } = tools.run("xcrun", "stapler", "staple", path)
    if (exitCode === 0) return
    if (tried === TICKET_TRIES) throw new Error(`there is no ticket for ${basename(path)}: ${(err || out).trim()}`)
    await tools.sleep(ASKED_EVERY)
  }
}

/** Why macOS does not take the notarized application and its image as they are, without asking Apple. */
export function ticketProblems(app: string, image: string, tools: Tools) {
  const { signed, notarized, stapled } = macSigning(app, tools)
  const opened = tools.run("spctl", "-a", "-t", "open", "--context", "context:primary-signature", "-vv", image)
  return [
    ...(signed && notarized ? [] : [`${basename(app)}: macOS does not know it as notarized`]),
    ...(stapled ? [] : [`${basename(app)}: it carries no ticket`]),
    ...(/source=Notarized Developer ID/.test(`${opened.out}${opened.err}`) ? [] : [`${basename(image)}: macOS does not know it as notarized`]),
    ...(tools.run("xcrun", "stapler", "validate", image).exitCode === 0 ? [] : [`${basename(image)}: it carries no ticket`]),
  ]
}

/** `key` is asked for only when something is sent. */
export async function notarize({ release, key }: { release: string; key: () => readonly string[] }, tools: Tools = TOOLS) {
  const given = latest(before(release, "notarize"))
  const account = given.dryRun ? [] : key()
  return carryOut(release, "notarize", given, given.output, tools, async (into, facts) => {
    const app = join(into, appBundle(given.channel))
    const sent: Submission[] = []
    facts.sent = sent
    ask(tools, "copying the signed application", "cp", "-Rc", join(release, FOLDERS.sign, basename(app)), into)
    if (!given.dryRun) {
      const archive = join(into, `${basename(app)}.zip`)
      await archiveApplication(app, archive)
      await accepted(archive, account, sent, tools)
      rmSync(archive)
      await staple(app, tools)
    }
    const image = makeImage(app, join(into, "release"), tools)
    ask(tools, `signing ${basename(image)}`, "codesign", "--force", "--sign", given.identity, given.identity === AD_HOC ? "--timestamp=none" : "--timestamp", image)
    if (!given.dryRun) {
      await accepted(image, account, sent, tools)
      await staple(image, tools)
    }
    const problems = given.dryRun ? [] : ticketProblems(app, image, tools)
    if (problems.length > 0) return problems
    const was = JSON.parse(readFileSync(join(release, FOLDERS.sign, "candidate.json"), "utf8")) as Candidate
    facts.bundleSha256 = (await asCandidate({ app, was, of: given, publishedAt: String(given.facts.publishedAt) }, tools)).bundleSha256
    return []
  })
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { release: { type: "string" } } })
  const key = () => [
    "--key", named("APPLE_API_KEY", "the file with the key of App Store Connect"),
    "--key-id", named("APPLE_API_KEY_ID", "that key"),
    "--issuer", named("APPLE_API_ISSUER", "who issued it"),
  ]
  console.log(JSON.stringify(await notarize({ release: releaseFolder(values.release), key }), null, 2))
}
