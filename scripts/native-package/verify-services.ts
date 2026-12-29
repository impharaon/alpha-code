#!/usr/bin/env bun
// Uses the services of a built candidate as a model does in a chat, away from the repository: documents that are read, changed, made
// and drawn, a video that is understood, a connector of the catalogue for each launcher, and the driver of the computer up to where it
// says what macOS does not allow it:
//
//   bun scripts/native-package/verify-services.ts --bundle "<…/Code Puppy.app>" [--evidence <folder>]
//
// The scenes are `codepuppy-desktop/tests/scenarios/packaged_services.rs`, built here as the candidate's desktop was and run from a folder
// of its own. What the application downloads on the first use of a service (`packages/ext/resources/pinned-files.json`: Python, ffmpeg,
// LibreOffice and the models of speech, 0.7 GB) is brought before that by the same declaration, into the cache of the builds, and checked
// there by its digest. The application checks it once more where it finds it, and asks nobody for it.
import { constants, copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { basename, dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { parsePinnedFiles } from "../../packages/ext/host/shared/pinned-files"
import { downloadBuildAsset } from "../../packages/ext/scripts/build-download"
import { subjectOf } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { ENGINE_DIRECTORY, SERVICE_TARGET } from "./candidate"
import { detachedFolder, machineFacts, madeFrom, openCandidate, sourceProblems, unpack } from "./detached"
import { outcomes } from "./evidence/runner"
import { player } from "./play"
import { expect, problems } from "./verify-candidate"

const SCENES = "packaged_services"
/** The scenes, by the name of their test, and what each shows. */
const SHOWN = {
  a_connector_of_the_catalogue_starts_without_any_tool_of_the_computer: "npx and uvx each fetch a connector of the catalogue and start it with the Node of the application and the Python it brings",
  the_code_of_a_plugin_runs_with_the_packages_it_asks_npm_for: "a plugin from a folder whose code needs a package of npm, and that one another, is installed on the page and its code runs in the engine",
  an_installation_an_extension_declares_runs_on_the_programs_of_the_application: "an installation that an extension declares with npx or uvx runs outside the fence, on the same Node and a Python of its own",
  a_connector_in_a_container_is_used_whenever_docker_is_there: "a connector that is an image is made in a container outside the fence, used, ended when it is switched off, and comes back by itself once Docker is there again",
  a_connector_of_an_application_reaches_it_wherever_it_listens: "a connector of an application of this computer is let to where that application listens now and to no other program, also after the application was opened again somewhere else",
  the_connectors_of_the_application_run_once_they_are_used: "all six connectors of the application can be used while none of them runs, and a call to one starts that one alone",
  documents_are_read_and_changed_in_a_chat: "a Word document is read, and a workbook is changed and read again",
  a_document_is_made_drawn_and_looked_at_in_a_chat: "a Word document is made with what the application brings, drawn by LibreOffice inside the fence and checked in the same chat once that is ready; a workbook is calculated",
  a_video_is_understood_on_this_computer: "what two people say in a video is written down, and what one of its pictures says is read",
  the_computer_driver_says_what_it_lacks_and_asks_nobody: "the driver starts when it is used, says that macOS does not allow it anything, and macOS asks nothing",
}
/** For languages the other models do not know, and as large as all of them together. No scene speaks one. */
const LEFT_OUT = "speech-model/any/whisper-turbo-q5"
export const EVIDENCE_FILE = "services-evidence.json"

/** Lays out what the application in `app` pins for this platform below `folder`, as it lies in a data root. */
async function bringPinnedFiles(app: string, folder: string) {
  const { files } = parsePinnedFiles(JSON.parse(readFileSync(join(app, ENGINE_DIRECTORY, "pinned-files.json"), "utf8")))
  const platform = `${SERVICE_TARGET.platform}-${SERVICE_TARGET.arch}`
  const wanted = files.filter(({ id, target }) => (target === "any" || target === platform) && id !== LEFT_OUT)
  for (const { id, originUrl: url, sha256, bytes } of wanted) {
    const { path } = await downloadBuildAsset({ component: id, pin: { url, sha256, bytes } })
    const file = join(folder, id, decodeURIComponent(basename(new URL(url).pathname)))
    mkdirSync(dirname(file), { recursive: true })
    copyFileSync(path, file, constants.COPYFILE_FICLONE)
  }
  return wanted.map(({ id, sha256 }) => ({ id, sha256 }))
}

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, evidence: { type: "string" } } })
  if (!values.bundle) throw new Error("--bundle names the application to check")
  const opened = openCandidate(values.bundle)
  const { candidate, runtime } = opened
  const foreignSource = sourceProblems(candidate)
  if (foreignSource.length > 0) throw new Error(foreignSource.join("\n"))
  const scenes = await buildReleaseTest(SCENES, candidate.channel, candidate.buildId)

  const folder = detachedFolder("native-services")
  try {
    const app = unpack(opened, join(folder, "Applications"))
    const pinned = join(folder, "pinned-files")
    const brought = await bringPinnedFiles(app, pinned)
    const play = player(folder, app, { CODEPUPPY_PINNED_FILES: pinned })
    const tests = Object.keys(SHOWN)
    const { out, facts: played } = await play("the services", SCENES, scenes, tests.length, "--ignored", "--test-threads=1")
    const actual = outcomes(out)
    const held = (test: string) => actual.get(test) === "ok"
    expect(tests.length > 0 && actual.size === tests.length, "unexpected service selection")
    for (const test of tests) expect(held(test), `${test} was not played`)
    const facts = {
      schemaVersion: 1,
      status: problems.length === 0 ? "passed" : "failed",
      checkedAt: new Date().toISOString(),
      machine: machineFacts(),
      candidate: subjectOf(candidate, runtime, madeFrom(candidate)),
      cases: Object.fromEntries(tests.map((test) => [`${played.test}::${test}`, held(test) ? "ok" : "FAILED"])),
      shown: SHOWN,
      pinnedFiles: brought,
      scenes: played,
      notShown: [
        "a registry of connectors or of packages itself: a server on this computer stands for npm and PyPI and hands out what was made for the run",
        "a real Docker and an application of the user: a socket of the run plays Docker, and the application is a small one made for it",
        "that a pinned file is downloaded: it lies in the data root before the first use",
        "a press or a key of the driver of the computer: macOS has not allowed it to look or to press, and is not asked",
      ],
    }
    console.log(JSON.stringify(facts, null, 2))
    if (values.evidence) {
      mkdirSync(resolve(values.evidence), { recursive: true })
      writeFileSync(join(resolve(values.evidence), EVIDENCE_FILE), `${JSON.stringify(facts, null, 2)}\n`, {flag:"wx"})
    }
    if (problems.length > 0) throw new Error(`the candidate does not hold:\n${problems.join("\n")}`)
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
