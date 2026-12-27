#!/usr/bin/env bun
// Walks one user through a built candidate, away from the repository, keeps the ids each action has at every layer, and plays the two
// first scenes (T05) over the same engine:
//
//   bun scripts/native-package/verify-t22-t25.ts --bundle "<…/Code Puppy.app>" [--benchmarks <t25-benchmarks.json>] [--evidence <folder>]
//
// The journey is `codepuppy-desktop/tests/scenarios/candidate_core_journey.rs`, built here as the candidate's desktop was and run from
// a folder of its own. It starts the desktop twice, each time as a new process of the operating system over the same data root. The
// engine is the one inside the unpacked application, as its own processes in their own sandbox. The desktop is the same library linked
// into the test program, because the application itself would use this computer's key store, browser and network. With `--benchmarks` a kept T25 report is checked
// again: that it is whole, that its numbers are what its runs come to, that every invariant is zero in every run, and that every run
// was of this very package. Another package of the same source has to be measured itself: nothing but what the source shows is carried over.
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { checkSummary } from "./evidence/runner"
import { parseArgs } from "node:util"
import { carriedProblems, subjectOf, type Report } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { detachedEnvironment, detachedFolder, developerFolders, machineFacts, madeFrom, openCandidate, place, sourceProblems, unpack } from "./detached"
import { expect, foreign, problems, watch } from "./verify-candidate"

const JOURNEY = "candidate_core_journey"
/** What is saved in the settings, and a prompt whose answer never arrived. Each is a test of its own. */
const SCENES = "first_scenes_c5"
const TRACE = "T22-TRACE "
/** The one walk through the program that STEPS describes; its other test looks at the connectors alone. */
const WALK = "one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one"
export const EVIDENCE_FILE = "t22-evidence.json"

/** What the first start of the application goes through, in order, and what the next one does. */
const FIRST_START = [
  "first frame",
  "font size",
  "sign-in",
  "a key of a built-in provider",
  "a custom provider",
  "preview",
  "read only",
  "first prompt, allowed once",
  "second prompt, allowed for good",
  "third prompt, allowed by the rule",
  "planted approvals",
  "an extension from the chat",
  "a connector of another tool",
  "a question of a connector",
  "a folder outside the project",
  "without a sandbox",
  "a prompt that is stopped",
  "a prompt over a broken stream",
  "a plan",
  "a byok model",
  "a custom model",
  "shutdown",
]
const NEXT_START = [
  "restored without an engine",
  "a chat of the last start",
  "a prompt after the restart",
  "a new command after the restart",
  "planted source",
  "shutdown",
]
const STEPS = ["engine", ...FIRST_START, ...NEXT_START]

interface Step {
  step: string
  ids: any
}

/**
 * Checks that each prompt is one and the same thing from the press to the model, and that the chat goes on in the next start where the
 * first one left it. Returns what was started, by the ids of its processes.
 */
function followed(trace: Step[]) {
  expect(Bun.deepEquals(trace.map((one) => one.step), STEPS), `the journey went through ${trace.map((one) => one.step).join(", ")}`)
  const prompts = trace.filter((one) => one.ids.model?.request)
  const messages = new Set(prompts.map((one) => one.ids.submission.messageId))
  expect(messages.size === prompts.length && prompts.length === 16, `${prompts.length} prompts have ${messages.size} ids`)
  expect(new Set(prompts.map((one) => one.ids.submission.sessionId)).size === 1, "the prompts are of more than one session")
  for (const { step, ids } of prompts) {
    expect(ids.engine.historyMessageId === ids.submission.messageId, `${step}: the engine keeps it under another id`)
    expect(ids.model["x-opencode-session-id"] === ids.submission.sessionId, `${step}: the model was asked for another session`)
    expect(!ids.approval || ids.approval.toolCall === ids.model.toolCall, `${step}: another call was allowed`)
  }
  const at = (step: string) => trace.find((one) => one.step === step)?.ids
  expect(at("first frame")?.engineProcesses === 0 && at("first frame")?.keyStoreReads === 0 && at("first frame")?.requests === 0, "the first frame needed something")
  expect(at("restored without an engine")?.engineProcesses === 0, "what is restored needed an engine")
  const [left, found] = [at("a custom model"), at("a chat of the last start")]
  const same = !!left && Bun.deepEquals(found?.submission, left.submission) && found?.engine.prompts === left.engine.prompts
  expect(same, "the next start found another chat than the first one left")
  const ends = trace.filter((one) => one.step === "shutdown").map((one) => one.ids)
  for (const ids of ends) expect(ids.ownedChildrenAfterExit === 0, `${ids.ownedChildrenAfterExit} processes were left`)
  const processes = (name: string) => new Set(ends.map((ids) => ids[name]).filter(Number.isInteger)).size
  return { desktopHosts: ends.length, desktopProcesses: processes("desktopPid"), engineProcesses: processes("enginePid") }
}

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, benchmarks: { type: "string" }, evidence: { type: "string" } } })
  if (!values.bundle) throw new Error("--bundle names the application to check")
  const opened = openCandidate(values.bundle)
  const { candidate, runtime } = opened
  const subject = subjectOf(candidate, runtime, madeFrom(candidate))
  // Numbers of another package are none of this one, whatever its journey shows.
  const foreignNumbers = values.benchmarks ? carriedProblems(JSON.parse(readFileSync(resolve(values.benchmarks), "utf8")) as Report, subject) : []
  if (foreignNumbers.length > 0) throw new Error(foreignNumbers.join("\n"))
  const foreignSource = sourceProblems(candidate)
  if (foreignSource.length > 0) throw new Error(foreignSource.join("\n"))
  const [journey, scenes] = [await buildReleaseTest(JOURNEY, candidate.channel, candidate.buildId), await buildReleaseTest(SCENES, candidate.channel, candidate.buildId)]

  const folder = detachedFolder("native-journey")
  try {
    const app = unpack(opened, join(folder, "Applications"))
    const work = join(folder, "elsewhere")
    mkdirSync(work)
    const environment = { ...detachedEnvironment(folder), CODEPUPPY_CANDIDATE_APP: app }
    /** Runs the test program `built` in that folder, all of it or `only` what is named. That has to pass, which are `tests`. */
    const play = async (what: string, name: string, built: string, tests: number, ...only: string[]) => {
      const program = place(built, join(folder, "runner", name))
      const watched = watch(folder)
      const began = performance.now()
      const child = Bun.spawn([program.path, ...only, "--nocapture"], { cwd: work, env: environment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
      const [out, err, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
      const seconds = Math.round((performance.now() - began) / 100) / 10
      const seen = foreign(what, await watched.end(), folder, developerFolders())
      // All it said: a run that went wrong is told by the order of what happened in it, and not tried again.
      expect(exit === 0 && out.includes(`test result: ok. ${tests} passed; 0 failed`), `${what} ended with ${exit}:\n${out}${err}`)
      return { out, pid: child.pid, facts: { test: `codepuppy-desktop/tests/scenarios/${name}.rs`, testProgramSha256: program.sha256, exit, seconds, environment: Object.keys(environment).sort(), ...seen } }
    }
    const { out, pid, facts: played } = await play("the journey", JOURNEY, journey, 1, WALK, "--exact")
    expect(checkSummary(out, 1, played.exit), "journey did not complete exactly once")
    const trace = out.split("\n").flatMap((line) => (line.includes(TRACE) ? [JSON.parse(line.slice(line.indexOf(TRACE) + TRACE.length)) as Step] : []))
    const started = followed(trace)
    const twice = started.desktopHosts === 2 && started.desktopProcesses === 2 && started.engineProcesses >= 2
    expect(twice && trace.every((one) => one.ids.desktopPid !== pid), `the journey started ${JSON.stringify(started)}`)
    const engine = trace[0]?.ids
    const inside = typeof engine?.entry === "string" && existsSync(engine.entry) && realpathSync(engine.entry).startsWith(`${realpathSync(app)}/`)
    expect(engine?.source === "candidate" && inside, `the engine is ${JSON.stringify(engine)}, and not the unpacked candidate's`)
    if (engine) engine.entry = String(engine.entry).replace(`${folder}/`, "")
    const firstScenes = await play("the first scenes", SCENES, scenes, 2)
    expect(checkSummary(firstScenes.out, 2, firstScenes.facts.exit), "incomplete first scenes")

    const facts = {
      schemaVersion: 1,
      status: problems.length === 0 ? "passed" : "failed",
      checkedAt: new Date().toISOString(),
      machine: machineFacts(),
      candidate: subject,
      /** What became of the case that is the journey, by its name: no other test of that file walked it. */
      cases: { [`${played.test}::${WALK}`]: played.exit === 0 ? "ok" : "FAILED" },
      journey: played,
      firstScenes: firstScenes.facts,
      /** What "the next start" of the journey is, and what it is not. */
      reopen: {
        ...started,
        how: "each start is a new process of the operating system. The second begins when the first has ended and nothing it started is left; the two share the data root, the file that stands for the key store, and the servers of the test. Font size, account, models, chosen model and folder are there before the second start has an engine; the chat is found in the list of past ones and read from a new process of the candidate's engine",
        packagedProgram: "the program of the application itself is started again on its own data root by --headless-smoke and --engine-smoke only (verify-candidate.ts), which open no window and go through no step of this journey",
      },
      trace,
      notShown: [
        "a window on a screen: every frame was drawn without an NSWindow, and every press went to that drawing",
        "the program of the application as the desktop: its library ran inside the test program",
        "the Keychain of macOS: a file of the test keeps the key that seals the credentials",
        "live services: account, catalog and models are servers on this computer. The BYOK and the custom model answer in full over the application's proxy and TLS, under a certificate made for the run; nothing was billed",
        "a chat with the engine's own plan agent, which no page of the desktop offers: that its plan folder can be written and that no .opencode appears is shown, by a chat in the automatic tier",
        "what the model hears of an install it asked for: the package is on record as soon as the user agrees, but the desktop does not answer the engine's question how it went (codepuppy.hub.request.request), so after twenty seconds the tool says that it was submitted",
      ],
    }
    console.log(JSON.stringify(facts, null, 2))
    if (problems.length > 0) throw new Error(`the candidate does not hold:\n${problems.join("\n")}`)
    if (values.evidence) {
      mkdirSync(resolve(values.evidence), { recursive: true })
      writeFileSync(join(resolve(values.evidence), EVIDENCE_FILE), `${JSON.stringify(facts, null, 2)}\n`)
    }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
