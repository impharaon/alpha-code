// The records of the permissions: every item of the matrix has an expected result, the cases it names are there, and a record that is
// missing, exchanged, changed or of another package is found. The one place that runs it is `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { existsSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { registeredTests } from "../native-architecture/ts-tests"
import { permissionSummary } from "./verify-permissions"
import { repository } from "./engine-runtime"
import { differences, EXPECTATIONS, factsOf, itemsOf, keyOf, MATRIX, missing, type Observation, type Package, type Report, recordOf, reportOf, reportProblems } from "./permissions"

const CANDIDATE = {
  platform: "macOS-arm64", engine: "2.6.7", buildId: "native267", sdkMode: "ts", sourceCommit: "a".repeat(40), bundleSha256: "b".repeat(64), node: "24.24.0",
  engineManifestSha256: "f".repeat(64),
} as Package
const ITEMS = itemsOf(MATRIX, EXPECTATIONS)
const RUN = { id: "run-1", testProgramSha256: "c".repeat(64), problems: [] }

/** A number that is enough, where that is all that is asked. */
const enough = (fact: unknown): unknown =>
  typeof fact === "object" && fact !== null
    ? "atLeast" in fact ? fact.atLeast : Object.fromEntries(Object.entries(fact).map(([name, inner]) => [name, enough(inner)]))
    : fact
/** Every item as it should be. A scene that is not written yet has a name here all the same. */
const EXPECTED = { ...EXPECTATIONS, scenes: Object.fromEntries(Object.entries(EXPECTATIONS.scenes).map(([id, scene]) => [id, { ...scene, scene: scene.scene ?? `scene of ${id}` }])) }
const OBSERVED: Observation[] = ITEMS.filter(({ scene }) => !EXPECTED.scenes[scene.id]!.blocked).map((item) => ({
  item: item.scene.id, from: item.from, to: item.to, run: RUN.id, scene: EXPECTED.scenes[item.scene.id]!.scene!,
  environment: "stand-ins", seen: "counted", facts: enough(factsOf(item, EXPECTED)) as Record<string, unknown>,
}))
const report = (observations = OBSERVED): Report => structuredClone(reportOf(CANDIDATE, RUN, observations, MATRIX, undefined, EXPECTED))
const problems = (made: Report, candidate = CANDIDATE) => reportProblems(made, candidate, MATRIX, undefined, EXPECTED)

test("every item of the matrix has a result that was written down before it is run", () => {
  expect(ITEMS).toHaveLength(64)
  expect(new Set(ITEMS.map(keyOf)).size).toBe(64)
  expect(Object.keys(EXPECTATIONS.scenes)).toEqual(MATRIX.cases.map(({ id }) => id))
  for (const { id, tier } of MATRIX.cases) {
    const { clauses, expected, facts, blocked, from, to } = EXPECTATIONS.scenes[id]!
    expect([id, clauses.length > 0, expected.length > 20, Object.keys(facts).length > 0]).toEqual([id, true, true, !blocked])
    // Only a scene with one tier may have another one before or after it, and the matrix names one of the two.
    if (from || to) expect([from ?? tier, to ?? tier]).toContain(tier)
  }
})

test("the cases that are named are there", () => {
  const gone: string[] = []
  for (const [id, { covered = [], legacy, scene }] of Object.entries(EXPECTATIONS.scenes)) {
    const named = [...covered.filter((one) => !one.in).map(({ test }) => test), ...(legacy?.samples ?? []), ...(scene ? [scene] : [])]
    for (const one of named) {
      const [file, name] = one.split("::") as [string, string]
      const path = join(repository, file)
      const source = existsSync(path) ? readFileSync(path, "utf8") : ""
      const is = file.endsWith(".rs") ? new RegExp(`#\\[test\\][^{}]*\\bfn ${name}\\(`).test(source) : registeredTests(source, path).some((test) => test.name === name)
      if (!is) gone.push(`${id}: ${one}`)
    }
  }
  expect(gone).toEqual([])
})

test("a record says both conclusions, and what is not known is not passed", () => {
  const of = (id: string, facts?: Record<string, unknown>) => {
    const item = ITEMS.find(({ scene }) => scene.id === id)!
    const seen = OBSERVED.find((one) => one.item === id)
    return recordOf(item, CANDIDATE, EXPECTED, seen && { ...seen, facts: { ...seen.facts, ...facts } })
  }
  expect(of("home")).toMatchObject({ correctness: "pass", difference: expect.any(String) })
  expect(of("home", { cards: 1 })).toMatchObject({ correctness: "fail", difference: expect.stringContaining("cards：应为 0，实为 1；处置：待定") })
  expect(of("home", { more: 1 })).toMatchObject({ correctness: "fail" })
  expect(of("opaque")).toMatchObject({ correctness: "unverified", blockedReason: expect.stringContaining("看不见") })
  expect(of("opaque", { cards: 1 })).toMatchObject({ correctness: "fail" })
  expect(of("windows")).toMatchObject({ correctness: "unverified", compatibility: "unverified", ownerTask: "T25", platform: "Windows" })
  expect(differences({ hits: { atLeast: 1 } }, { hits: 0 })).toHaveLength(1)
  expect(differences({ hits: { atLeast: 1 } }, {})).toHaveLength(1)
})

test("the records of a run hold, and one that is wrong does not", () => {
  expect(problems(report())).toEqual([])
  const says = (change: (made: Report) => void, candidate = CANDIDATE) => {
    const made = report()
    change(made)
    return problems(made, candidate).join("\n")
  }
  // Another package, by each thing that tells it from this one.
  for (const [name, value] of Object.entries({ platform: "macOS-x64", engine: "2.6.8", buildId: "native267RustAi", sdkMode: "rust", sourceCommit: "d".repeat(40), bundleSha256: "e".repeat(64), node: "22.0.0", engineManifestSha256: "0".repeat(64) }))
    expect(says(() => {}, { ...CANDIDATE, [name]: value })).toContain(`another package: ${name}`)
  expect(says((made) => (made.records[3]!.candidate = JSON.stringify({ ...CANDIDATE, node: "22.0.0" })))).toContain("steps/read-unsandboxed does not say what was found for it: candidate")
  expect(says((made) => made.run.problems.push("the scenes: opened a file of the developer"))).toContain("opened a file of the developer")
  // One that is missing, exchanged, there twice, or not in the form.
  expect(says((made) => made.records.splice(20, 1))).toContain("there are 63 records for 64 items")
  expect(says((made) => ([made.records[1], made.records[2]] = [made.records[2]!, made.records[1]!]))).toContain("steps/read-ask has no record in its place, but steps/read-auto")
  expect(says((made) => (made.records[2] = { ...made.records[1]!, toTier: "auto" }))).toContain("steps/read-auto does not say what was found for it")
  expect(says((made) => delete made.records[5]!.observed)).toContain("is not in the form of a record")
  // A conclusion nobody drew, a scene that did not run, and what another run or another scene saw.
  expect(says((made) => (made.records.find(({ caseId }) => caseId === "windows")!.correctness = "pass"))).toContain("windows/read-read does not say what was found for it: correctness")
  expect(says((made) => made.observations.splice(0, 1))).toContain("steps/read-read does not say what was found for it")
  expect(says((made) => (made.observations[4]!.run = "run-0"))).toContain("was observed in another run")
  expect(says((made) => (made.observations[4]!.scene = "another"))).toContain("which is not its scene")
  expect(says((made) => made.observations.push(made.observations[0]!))).toContain("steps/read-read was observed twice")
  expect(says((made) => (made.inputs.expectations = "0".repeat(64)))).toContain("the records were made with another expectations")
})

test("what nobody has a scene for is named", () => {
  const named = new Set(missing().map(({ scene }) => scene.id))
  for (const [id, { scene, blocked }] of Object.entries(EXPECTATIONS.scenes)) expect([id, named.has(id)]).toEqual([id, !scene && !blocked])
  expect(reportOf(CANDIDATE, RUN, []).records.map((record) => record.correctness)).toEqual(ITEMS.map(() => "unverified"))
})

test("runner problems invalidate a zero-failure count, missing items stay diagnostic", () => {
  const made = report()
  expect(permissionSummary(made)).toContain("diagnostic partial")
  made.run = { ...made.run, problems: ["program ended with 101"] }
  expect(permissionSummary(made)).toContain("diagnostic invalid, 1 runner problems")
})
