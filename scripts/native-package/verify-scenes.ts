#!/usr/bin/env bun
// Plays what a user meets in a built candidate when something goes wrong, or is installed, one program of scenes after the other:
//
//   bun scripts/native-package/verify-scenes.ts --bundle "<…/Code Puppy.app>" --evidence <folder> [--only recovery|installs] [--test <name>]
//
// `recovery` ends the engine while a turn, a card, a command, a subagent or an automation is under way (`packaged_recovery.rs`). `installs`
// has the real package managers of this computer, copied into a home of the run, install from a registry of the run (`real_installs.rs`).
// Nothing of the user is touched, and no notice comes on the screen.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { subjectOf } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { detachedFolder, machineFacts, madeFrom, openCandidate, sourceProblems, unpack } from "./detached"
import { repository } from "./engine-runtime"
import { inAHomeOfItsOwn, player } from "./play"
import { problems } from "./verify-candidate"

export const EVIDENCE_FILE = "scenes-evidence.json"
const PROGRAMS = {
  recovery: { program: "packaged_recovery", arguments: ["--ignored"] },
  // These take the managers from the folders of the developer, so what they open is not watched.
  installs: { program: "real_installs", arguments: [] },
}
type Name = keyof typeof PROGRAMS

/** The tests of `program`, as its source registers them. */
export const testsOf = (program: string) =>
  [...readFileSync(join(repository, `codepuppy-desktop/tests/scenarios/${program}.rs`), "utf8").matchAll(/^#\[test\]\n(?:#\[.*\]\n)*fn (\w+)\(/gm)].map((found) => found[1]!)
/** What the test program says of `test`, whatever the scene wrote in between. */
const verdict = (test: string, out: string) => (new RegExp(`^test ${test} \\.\\.\\. (?:.*\\n)*?(?:.*\\b)?(ok|FAILED)$`, "m").exec(out)?.[1] ?? "not played")

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, evidence: { type: "string" }, only: { type: "string" }, test: { type: "string" } } })
  if (!values.bundle || !values.evidence) throw new Error("--bundle names the application to check, and --evidence the folder for what is found")
  if (values.only && !(values.only in PROGRAMS)) throw new Error(`--only is one of ${Object.keys(PROGRAMS).join(", ")}`)
  const opened = openCandidate(values.bundle)
  const { candidate, runtime } = opened
  const foreign = sourceProblems(candidate)
  if (foreign.length > 0) throw new Error(foreign.join("\n"))

  const [evidence, folder] = [resolve(values.evidence), detachedFolder("native-scenes")]
  const cases: Record<string, string> = {}
  try {
    const app = unpack(opened, join(folder, "Applications"))
    await inAHomeOfItsOwn(evidence, async (home) => {
      const play = player(folder, app, home)
      for (const name of (values.only ? [values.only] : Object.keys(PROGRAMS)) as Name[]) {
        const { program, arguments: more } = PROGRAMS[name]
        const tests = testsOf(program).filter((test) => !values.test || test === values.test)
        const built = await buildReleaseTest(program, candidate.channel, candidate.buildId)
        const asked = [...more, "--test-threads=1", "--exact", ...tests]
        const out = name === "installs"
          ? await new Response(Bun.spawn([built, ...asked, "--nocapture"], { cwd: folder, env: { ...process.env, CODEPUPPY_CANDIDATE_APP: app }, stdout: "pipe", stderr: "inherit" }).stdout).text()
          : (await play(name, program, built, tests.length, ...asked)).out
        for (const test of tests) cases[`codepuppy-desktop/tests/scenarios/${program}.rs::${test}`] = verdict(test, out)
      }
    })
    const failed = Object.entries(cases).filter(([, said]) => said !== "ok").map(([test, said]) => `${test}: ${said}`)
    const status = failed.length + problems.length === 0 ? "passed" : "failed"
    const facts = { schemaVersion: 1, status, checkedAt: new Date().toISOString(), machine: machineFacts(), candidate: subjectOf(candidate, runtime, madeFrom(candidate)), cases, problems }
    mkdirSync(evidence, { recursive: true })
    writeFileSync(join(evidence, EVIDENCE_FILE), `${JSON.stringify(facts, null, 2)}\n`)
    console.table(cases)
    if (status === "failed") throw new Error(`the candidate does not hold:\n${[...failed, ...problems].join("\n")}`)
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
