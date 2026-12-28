#!/usr/bin/env bun
// Plays the scenes of the permissions on a built candidate, and leaves one record for each item of the matrix:
//
//   bun scripts/native-package/verify-permissions.ts --bundle "<…/Code Puppy.app>" --evidence <folder> [--missing]
//   bun scripts/native-package/verify-permissions.ts --check <permission-evidence.json> --bundle "<…/Code Puppy.app>"
//   bun scripts/native-package/verify-permissions.ts --plan
//
// A scene writes what it counted for an item into the folder it is given (`CODEPUPPY_PERMISSION_FACTS`), as one JSON file; the file says the
// run it is of. What should have happened stands in `permission-expectations.json` and in no scene. `--missing` lets a run go through while
// items have no scene yet: their records say `unverified`. Without it, and with `--check`, every item needs its scene. `--plan` runs nothing.
//
// Docker, the applications, the proxies and every server are played on this computer; nothing of the user is touched.
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { permissionIssues } from "./evidence/runner"
import { subjectOf } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { ENGINE_DIRECTORY, RUNTIME_MANIFEST } from "./candidate"
import { detachedFolder, madeFrom, openCandidate, sourceProblems, unpack } from "./detached"
import { EVIDENCE_FILE, EXPECTATIONS, itemsOf, keyOf, MATRIX, missing, type Observation, type Package, type Report, reportOf, reportProblems } from "./permissions"
import { inAHomeOfItsOwn, player } from "./play"
import { problems as wentWrong } from "./verify-candidate"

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

async function main() {
  const { values } = parseArgs({
    options: {
      bundle: { type: "string" }, evidence: { type: "string" }, check: { type: "string" },
      missing: { type: "boolean", default: false }, plan: { type: "boolean", default: false },
    },
  })
  if (values.plan) return plan()
  if (!values.bundle) throw new Error("--bundle names the application the records are of")
  const opened = openCandidate(values.bundle)
  const { candidate, runtime } = opened
  const engineManifestSha256 = sha256(readFileSync(join(values.bundle, ENGINE_DIRECTORY, RUNTIME_MANIFEST)))
  const subject: Package = { ...subjectOf(candidate, runtime, madeFrom(candidate)), node: runtime.node, engineManifestSha256 }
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
  const foreign = [...sourceProblems(candidate), ...without]
  if (foreign.length > 0) throw new Error(foreign.join("\n"))

  const folder = detachedFolder("native-permissions")
  try {
    const app = unpack(opened, join(folder, "Applications"))
    const [facts, run] = [join(folder, "facts"), crypto.randomUUID()]
    mkdirSync(facts)
    const digests: string[] = []
    await inAHomeOfItsOwn(values.evidence, async (home) => {
      const play = player(folder, app, { ...home, CODEPUPPY_PERMISSION_FACTS: facts, CODEPUPPY_PERMISSION_RUN: run })
      for (const [program, tests] of scenesByProgram()) {
        const built = await buildReleaseTest(program, candidate.channel, candidate.buildId)
        digests.push(sha256(readFileSync(built)))
        // A scene that breaks off leaves its item without a result, and the others go on.
        await play(program, program, built, tests.length, "--ignored", "--test-threads=1", "--exact", ...tests)
      }
    })
    const observations = readdirSync(facts).toSorted().map((file): Observation => JSON.parse(readFileSync(join(facts, file), "utf8")))
    const report = reportOf(subject, { id: run, testProgramSha256: sha256(digests.join("\n")), problems: [...wentWrong] }, observations)
    mkdirSync(resolve(values.evidence), { recursive: true })
    writeFileSync(join(resolve(values.evidence), EVIDENCE_FILE), `${JSON.stringify(report, null, 2)}\n`, {flag:"wx"})
    const problems = reportProblems(report, subject)
    if (problems.length > 0) throw new Error(`the records do not hold:\n${problems.join("\n")}`)
    console.log(permissionSummary(report))
    const failed = report.records.filter(({ compatibility, correctness }) => [compatibility, correctness].includes("fail"))
    if (failed.length > 0) throw new Error(`not as expected:\n${failed.map(({ caseId, fromTier, toTier, difference }) => `${caseId}/${fromTier}-${toTier}: ${difference}`).join("\n")}`)
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) await main()
