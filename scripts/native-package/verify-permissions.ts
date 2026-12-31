#!/usr/bin/env bun
// Plays the scenes of the permissions on a built candidate, and leaves one record for each item of the matrix:
//
//   bun scripts/native-package/verify-permissions.ts --bundle "<…/Code Puppy.app>" --evidence <folder> [--missing]
//   bun scripts/native-package/verify-permissions.ts --check <permission-evidence.json> --bundle "<…/Code Puppy.app>"
//   bun scripts/native-package/verify-permissions.ts --bundle "<…/Code Puppy.app>" --evidence <folder> --scene <name> [--scene <name>]
//   bun scripts/native-package/verify-permissions.ts --replay <folder of a run by names> [--bundle "<…/Code Puppy.app>"]
//   bun scripts/native-package/verify-permissions.ts --plan
//
// A scene writes what it counted for an item into the folder it is given (`CODEPUPPY_PERMISSION_FACTS`), as one JSON file; the file says the
// run it is of. What should have happened stands in `permission-expectations.json` and in no scene. `--missing` lets a run go through while
// items have no scene yet: their records say `unverified`. Without it, and with `--check`, every item needs its scene. `--plan` runs nothing.
//
// `--scene` plays only the scenes it names, whether an item names them or not, and leaves one record of them (`permission-scenes.ts`).
// `--replay` judges such a run again by what is kept of it, and starts nothing. With `--bundle` it has to be a run of that application.
//
// Docker, the applications, the proxies and every server are played on this computer; nothing of the user is touched. What a scene uses of
// this computer all the same is named by whoever starts it (`NAMED`), and without that name it is not played.
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { userInfo } from "node:os"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { permissionIssues } from "./evidence/runner"
import { subjectOf } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { ENGINE_DIRECTORY, RUNTIME_MANIFEST } from "./candidate"
import { detachedFolder, madeFrom, type Opened, openCandidate, sourceProblems, unpack } from "./detached"
import { isKept, keep, type Program, PROGRAMS, replay, sceneSummary } from "./permission-scenes"
import { EVIDENCE_FILE, EXPECTATIONS, itemsOf, keyOf, MATRIX, missing, type Observation, type Package, type Report, reportOf, reportProblems } from "./permissions"
import { inAHomeOfItsOwn, player } from "./play"
import { problems as wentWrong } from "./verify-candidate"
import { testsOf } from "./verify-scenes"

const sha256 = (bytes: string | Buffer) => new Bun.CryptoHasher("sha256").update(bytes).digest("hex")

/** The test programs with scenes, and the tests of each, by what the expectations name. */
function scenesByProgram() {
  const named = new Set(Object.values(EXPECTATIONS.scenes).flatMap(({ scene }) => (scene ? [scene] : [])))
  const programs = new Map<string, string[]>()
  for (const [file, test] of [...named].map((scene) => scene.split("::") as [string, string])) {
    const program = /([^/]+)\.rs$/.exec(file)![1]!
    programs.set(program, [...(programs.get(program) ?? []), test])
  }
  return programs
}

/** What there is of each item, for whoever writes the next scene. */
function plan() {
  for (const item of itemsOf(MATRIX, EXPECTATIONS)) {
    const { scene, blocked, covered = [] } = EXPECTATIONS.scenes[item.scene.id]!
    console.log(`${keyOf(item)}: ${blocked ? "T25" : (scene ?? "no scene")}`)
    for (const { test, level, lacks, in: lane } of covered) console.log(`    ${level} ${test}${lane ? ` (${lane})` : ""}${lacks ? `, lacks: ${lacks}` : ""}`)
  }
  console.log(`${missing().length} items without a scene`)
}

export function permissionSummary(report: Report) {
  const { records } = report
  const diag = permissionIssues(report)
  const validity = !diag.valid ? "invalid" : diag.failed ? "failed" : diag.incomplete ? "partial" : "complete"
  const count = (field: "compatibility" | "correctness") => {
    const of = (verdict: string) => records.filter((record) => record[field] === verdict).length
    return `${field}: ${["pass", "fail", "unverified", "notApplicable"].map((verdict) => `${of(verdict)} ${verdict}`).join(", ")}`
  }
  return `diagnostic ${validity}, ${report.run.problems.length} runner problems, ${records.length} records, ${count("compatibility")}; ${count("correctness")}`
}

/**
 * The scenes `names`, each once, and the program that has them. One it does not have is a mistake of whoever asks, and no scene that did not
 * run. So is one of the other program: a run is of one, and what it printed and how it ended are that one's.
 */
export function scenesNamed(names: string[]): { program: Program; scenes: string[] } {
  const program = PROGRAMS.find((one) => testsOf(one).includes(names[0]!)) ?? PROGRAMS[0]
  const there = testsOf(program)
  const unknown = names.filter((name) => !there.includes(name))
  if (unknown.length > 0) throw new Error(`${program} has no scene ${unknown.join(", ")}`)
  return { program, scenes: [...new Set(names)] }
}

/** The scenes that use something of this computer nobody plays, each with the variable that names it. */
export const NAMED: Record<string, string> = {
  a_connector_in_a_real_docker_container_isolates_loopback_from_host: "CODEPUPPY_DOCKER_IMAGE",
}

/** What of the environment `given` the program of `scenes` is told: what they are named, and nothing else. Without a name a scene is blocked. */
export function toldTo(scenes: string[], given: Record<string, string | undefined>) {
  return Object.fromEntries(scenes.flatMap((scene) => {
    const variable = NAMED[scene]
    if (!variable) return []
    const name = given[variable]
    if (!name) throw new Error(`environment-blocked: ${scene} uses something of this computer, and ${variable} does not name it`)
    return [[variable, name]]
  }))
}

/** Plays the scenes of each program on the candidate, and gives what every program said and what the scenes counted. */
async function playOn(opened: Opened, evidence: string, programs: Map<string, string[]>) {
  // Said before a run of minutes in which such a scene could show nothing.
  const told = toldTo([...programs.values()].flat(), process.env)
  const { channel, buildId } = opened.candidate
  const folder = detachedFolder("native-permissions")
  try {
    const app = unpack(opened, join(folder, "Applications"))
    const [facts, run] = [join(folder, "facts"), crypto.randomUUID()]
    mkdirSync(facts)
    // The computer of a scene that installs something has a user, who has a name (`tests/support/computer.rs`).
    const { username } = userInfo()
    const played = await inAHomeOfItsOwn(evidence, async (home) => {
      const play = player(folder, app, { ...home, ...told, USER: username, LOGNAME: username, CODEPUPPY_PERMISSION_FACTS: facts, CODEPUPPY_PERMISSION_RUN: run })
      const ended: Awaited<ReturnType<typeof play>>[] = []
      for (const [program, tests] of programs) {
        const built = await buildReleaseTest(program, channel, buildId)
        // A scene that breaks off leaves its item without a result, and the others go on.
        ended.push(await play(program, program, built, tests.length, "--ignored", "--test-threads=1", "--exact", ...tests))
      }
      return ended
    })
    const observations = readdirSync(facts).toSorted().map((file): Observation => JSON.parse(readFileSync(join(facts, file), "utf8")))
    return { run, played, observations }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

/** The application at `bundle`, and all that tells it from another one. */
function packageAt(bundle: string) {
  const opened = openCandidate(bundle)
  const { candidate, runtime } = opened
  const engineManifestSha256 = sha256(readFileSync(join(bundle, ENGINE_DIRECTORY, RUNTIME_MANIFEST)))
  const subject: Package = { ...subjectOf(candidate, runtime, madeFrom(candidate)), node: runtime.node, engineManifestSha256 }
  return { opened, subject }
}

async function main() {
  const { values } = parseArgs({
    options: {
      bundle: { type: "string" }, evidence: { type: "string" }, check: { type: "string" },
      scene: { type: "string", multiple: true }, replay: { type: "string" },
      missing: { type: "boolean", default: false }, plan: { type: "boolean", default: false },
    },
  })
  if (values.plan) return plan()
  if (values.replay) {
    const { file, record } = replay(resolve(values.replay), values.bundle ? packageAt(values.bundle).subject : undefined)
    console.log(`${file}\n${sceneSummary(record)}`)
    if (record.status !== "passed") process.exitCode = 1
    return
  }
  const { program, scenes } = scenesNamed(values.scene ?? [])
  if (!values.bundle) throw new Error("--bundle names the application the records are of")
  const { opened, subject } = packageAt(values.bundle)
  const without = values.missing ? [] : missing().map((item) => `${keyOf(item)} has no scene`)

  if (values.check) {
    const report: Report = JSON.parse(readFileSync(resolve(values.check), "utf8"))
    const problems = [...reportProblems(report, subject), ...without]
    if (problems.length > 0) throw new Error(`these are no records of this candidate:\n${problems.join("\n")}`)
    console.log(permissionSummary(report))
    if (permissionIssues(report).failed) throw new Error("failed permission checks")
    return
  }
  if (!values.evidence) throw new Error("--evidence names the folder the records go to")
  const evidence = resolve(values.evidence)
  const foreign = [...sourceProblems(opened.candidate), ...(scenes.length > 0 ? [] : without)]
  if (foreign.length > 0) throw new Error(foreign.join("\n"))

  if (scenes.length > 0) {
    // Said before a run of minutes that could not be written down.
    if (isKept(evidence)) throw new Error(`${evidence} already keeps a run`)
    const { run, played, observations } = await playOn(opened, evidence, new Map([[program, scenes]]))
    const { out: stdout, err: stderr, facts } = played[0]!
    const { testProgramSha256, exit } = facts
    const record = keep(evidence, { program, candidate: subject, run: { id: run, testProgramSha256, exit, problems: [...wentWrong] }, scenes, observations }, { stdout, stderr })
    console.log(sceneSummary(record))
    if (record.status !== "passed") throw new Error(`these scenes did not pass: ${record.status}`)
    return
  }

  const { run, played, observations } = await playOn(opened, evidence, scenesByProgram())
  const testProgramSha256 = sha256(played.map(({ facts }) => facts.testProgramSha256).join("\n"))
  const report = reportOf(subject, { id: run, testProgramSha256, problems: [...wentWrong] }, observations)
  writeFileSync(join(evidence, EVIDENCE_FILE), `${JSON.stringify(report, null, 2)}\n`, {flag:"wx"})
  const problems = reportProblems(report, subject)
  if (problems.length > 0) throw new Error(`the records do not hold:\n${problems.join("\n")}`)
  console.log(permissionSummary(report))
  const failed = report.records.filter(({ compatibility, correctness }) => [compatibility, correctness].includes("fail"))
  if (failed.length > 0) throw new Error(`not as expected:\n${failed.map(({ caseId, fromTier, toTier, difference }) => `${caseId}/${fromTier}-${toTier}: ${difference}`).join("\n")}`)
}

if (import.meta.main) await main()
