#!/usr/bin/env bun
// Walks one user through a built candidate, away from the repository, and keeps the ids each action has at every layer:
//
//   bun scripts/native-package/verify-t22-t25.ts --bundle <…/CodePuppyNative.app> [--benchmarks <t25-benchmarks.json>] [--evidence <folder>]
//
// The journey is `codepuppy-desktop/tests/scenarios/candidate_core_journey.rs`, built here as the candidate's desktop was and run from
// a folder of its own. The engine is the one inside the unpacked application, as its own processes in their own sandbox. The desktop
// is the same library linked into the test program, because the application itself would use this computer's key store, browser and
// network. With `--benchmarks` a kept T25 report is checked again: that it is whole, that its numbers are what its runs come to, that
// every invariant is zero in every run, and that it was measured on the code of this candidate.
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { reportProblems, type Report } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { detachedEnvironment, detachedFolder, developerFolders, machineFacts, openCandidate, place, sourceProblems, unpack } from "./detached"
import { expect, foreign, problems, watch } from "./verify-candidate"

const JOURNEY = "candidate_core_journey"
const TRACE = "T22-TRACE "
const EVIDENCE_FILE = "t22-evidence.json"

/** What the journey goes through, in order. */
const STEPS = [
  "engine",
  "sign-in",
  "first prompt, allowed once",
  "second prompt, allowed for good",
  "third prompt, allowed by the rule",
  "fourth prompt, stopped",
  "fifth prompt, over a broken stream",
  "a custom model",
  "a byok model",
  "shutdown",
  "a prompt after the next start",
  "shutdown",
]

interface Step {
  step: string
  ids: any
}

/** Checks that each prompt is one and the same thing from the press to the model. Returns what was started, by the ids of its processes. */
function followed(trace: Step[]) {
  expect(Bun.deepEquals(trace.map((one) => one.step), STEPS), `the journey went through ${trace.map((one) => one.step).join(", ")}`)
  const prompts = trace.filter((one) => one.ids.submission)
  const messages = new Set(prompts.map((one) => one.ids.submission.messageId))
  expect(messages.size === prompts.length && prompts.length === 6, `${prompts.length} prompts have ${messages.size} ids`)
  expect(new Set(prompts.map((one) => one.ids.submission.sessionId)).size === 1, "the prompts are of more than one session")
  for (const { step, ids } of prompts) {
    expect(ids.engine.historyMessageId === ids.submission.messageId, `${step}: the engine keeps it under another id`)
    expect(ids.model["x-opencode-session-id"] === ids.submission.sessionId, `${step}: the model was asked for another session`)
    expect(!ids.approval || ids.approval.toolCall === ids.model.toolCall, `${step}: another call was allowed`)
  }
  const ends = trace.filter((one) => one.step === "shutdown").map((one) => one.ids)
  for (const ids of ends) expect(ids.ownedChildrenAfterExit === 0, `${ids.ownedChildrenAfterExit} processes were left`)
  const processes = (name: string) => new Set(ends.map((ids) => ids[name]).filter(Number.isInteger)).size
  return { desktopHosts: ends.length, desktopProcesses: processes("desktopPid"), engineProcesses: processes("enginePid") }
}

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, benchmarks: { type: "string" }, evidence: { type: "string" } } })
  if (!values.bundle) throw new Error("--bundle names the application to check")
  const { bundle, candidate } = openCandidate(values.bundle)
  const foreignSource = sourceProblems(candidate)
  if (foreignSource.length > 0) throw new Error(foreignSource.join("\n"))
  const built = await buildReleaseTest(JOURNEY, candidate.channel)

  const folder = detachedFolder("native-journey")
  try {
    const app = unpack(bundle, join(folder, "Applications"))
    const program = place(built, join(folder, "runner", JOURNEY))
    const work = join(folder, "elsewhere")
    mkdirSync(work)
    const environment = { ...detachedEnvironment(folder), CODEPUPPY_CANDIDATE_APP: app }
    const watched = watch(folder)
    const began = performance.now()
    const child = Bun.spawn([program.path, "--nocapture"], { cwd: work, env: environment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
    const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    const seconds = Math.round((performance.now() - began) / 100) / 10
    const seen = foreign("the journey", await watched.end(), folder, developerFolders())
    expect(code === 0 && /test result: ok\. 1 passed; 0 failed/.test(out), `the journey ended with ${code}:\n${out.slice(-2_000)}${err.slice(-4_000)}`)
    const trace = out.split("\n").flatMap((line) => (line.includes(TRACE) ? [JSON.parse(line.slice(line.indexOf(TRACE) + TRACE.length)) as Step] : []))
    const started = followed(trace)
    expect(Bun.deepEquals(started, { desktopHosts: 2, desktopProcesses: 1, engineProcesses: 2 }), `the journey started ${JSON.stringify(started)}`)
    const engine = trace[0]?.ids
    const inside = typeof engine?.entry === "string" && existsSync(engine.entry) && realpathSync(engine.entry).startsWith(`${realpathSync(app)}/`)
    expect(engine?.source === "candidate" && inside, `the engine is ${JSON.stringify(engine)}, and not the unpacked candidate's`)
    if (engine) engine.entry = String(engine.entry).replace(`${folder}/`, "")

    const facts = {
      schemaVersion: 1,
      status: problems.length === 0 ? "passed" : "failed",
      checkedAt: new Date().toISOString(),
      machine: machineFacts(),
      candidate,
      journey: {
        test: `codepuppy-desktop/tests/scenarios/${JOURNEY}.rs`,
        testProgramSha256: program.sha256,
        exit: code,
        seconds,
        environment: Object.keys(environment).sort(),
        ...seen,
      },
      /** What "the next start" of the journey is, and what it is not. */
      reopen: {
        ...started,
        how: "the second DesktopHost is assembled in the same test process and the same Machine, over the data root the first one left; the engine of the unpacked candidate is started again as a new process",
        acrossDesktopProcesses: "the packaged program is started again on its own data root by --headless-smoke and --engine-smoke only (verify-candidate.ts), which open no window and go through no step of this journey",
      },
      trace,
      notShown: [
        "a second process of the desktop in this journey: closing the packaged application and opening it again with a window is open",
        "a window on a screen: every frame was drawn without one",
        "the program of the application as the desktop: its library ran inside the test program, over a key store, a browser and an account service of the test",
        "an answer of a custom or a BYOK model: only that the request leaves for the right server through the application's proxy",
      ],
    }
    console.log(JSON.stringify(facts, null, 2))
    if (values.benchmarks) {
      const report = JSON.parse(readFileSync(resolve(values.benchmarks), "utf8")) as Report
      problems.push(...reportProblems(report).map((problem) => `T25 ${problem}`))
      expect(report.candidate.sourceCommit === candidate.sourceCommit, `T25 was measured on ${report.candidate.sourceCommit}, and this is ${candidate.sourceCommit}`)
    }
    if (problems.length > 0) throw new Error(`the journey does not hold:\n${problems.join("\n")}`)
    if (values.evidence) {
      mkdirSync(resolve(values.evidence), { recursive: true })
      writeFileSync(join(resolve(values.evidence), EVIDENCE_FILE), `${JSON.stringify(facts, null, 2)}\n`)
    }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
