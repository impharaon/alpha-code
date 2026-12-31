// The records of the permissions: every item of the matrix has an expected result, the cases it names are there, and a record that is
// missing, exchanged, changed or of another package is found. And scenes played by their names: what their program printed is told apart
// from what it started itself, and a run that was kept is judged again. The one place that runs it is `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { registeredTests } from "../native-architecture/ts-tests"
import { NAMED, permissionSummary, scenesNamed, toldTo } from "./verify-permissions"
import { repository } from "./engine-runtime"
import { hash } from "./evidence/journal"
import { checkSummary, outcomes, summaryProblems, wholeRun } from "./evidence/runner"
import { boundTo, isKept, itemsOfScene, judged, keep, type Kept, PROGRAMS, replay, type SceneRecord, SCENES_FILE, sceneSummary } from "./permission-scenes"
import { differences, EXPECTATIONS, factsOf, itemsOf, keyOf, MATRIX, missing, type Observation, type Package, type Report, recordOf, reportOf, reportProblems } from "./permissions"
import { testsOf, verdict } from "./verify-scenes"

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

const ONCE = "one_answer_and_one_call_leave_the_fence_once"
const STALE = "a_finished_subagent_never_lets_a_later_step_leave_the_fence"
const INSTALL = "an_installation_in_ask_tier_asks_once_and_only_for_that_command"
/** One of the other program, which counts for the item `home`. */
const HOME = "an_automatic_chat_reaches_a_public_site_once_without_remembering_it"
const IN_DOCKER = "a_connector_in_a_real_docker_container_isolates_loopback_from_host"
// What `packaged_permissions` printed in `/Users/Shared/cp-evidence/p20/1229-193938/three` and `…/1229-200022/three`, where only the words of
// the installation are shortened. That scene starts its own program once more, which prints a run of its own among them.
const RED = [
  "", "running 3 tests", `test ${STALE} ... ok`, `test ${INSTALL} ... FAILED`, `test ${ONCE} ... FAILED`, "",
  "failures:", "", "failures:", `    ${INSTALL}`, `    ${ONCE}`, "",
  "test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 14 filtered out; finished in 16.29s", "", "",
].join("\n")
const INNER = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 16 filtered out; finished in 11.32s"
const OUTER = "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 15 filtered out; finished in 322.99s"
const GREEN = [
  "", "running 2 tests", `test ${INSTALL} ... `, "running 1 test", `test ${INSTALL} ... npm i -g cp-third`, "  1 cards, told: added 1 package in 204ms",
  "npm i -g cp-fourth", '  1 cards, told: {"error":{"type":"aborted","message":"The user declined this tool call"},"content":[]}',
  "cp-third", "  1 cards, told: cp-third 1.0.0", "ok", "", INNER, "", "ok", `test ${ONCE} ... ok`, "", OUTER, "", "",
].join("\n")
/** `text` with `now` in the place of `was`, which it has to have. */
const exchanged = (text: string, was: string, now: string) => {
  expect(text).toContain(was)
  return text.replace(was, () => now)
}

/** `GREEN`, in which the installation inside has come to `word` and its run ends with `summary`. */
const within = (word: string, summary = INNER) => exchanged(GREEN, `ok\n\n${INNER}`, `${word}\n\n${summary}`)
/** `GREEN`, in which the run inside begins with `cases` and says nothing of any, and ends with `summary`. */
const without = (cases: string, summary = INNER) => exchanged(GREEN, GREEN.slice(GREEN.indexOf("running 1 test\n"), GREEN.indexOf(INNER) + INNER.length), `running ${cases}\n\n${summary}`)
const INNER_RED = INNER.replace("ok. 1 passed; 0 failed", "FAILED. 0 passed; 1 failed")

// Red before: any one summary was a run. The green one here was refused for its second summary, and what is cut or has no beginning passed.
test("one whole run is told from the runs inside it, and nothing else is a green one", () => {
  expect(summaryProblems(GREEN, 2, 0)).toEqual([])
  expect([...outcomes(GREEN)]).toEqual([[INSTALL, "ok"], [ONCE, "ok"]])
  const cut = GREEN.slice(0, GREEN.indexOf(INNER) + INNER.length)
  const refused: [string, number, number | null, string][] = [
    [GREEN + GREEN, 2, 0, "2 runs one after the other"],
    [within("FAILED", INNER_RED), 2, 0, `the run inside ${INSTALL} is not green`],
    [within("ignored", INNER.replace("1 passed; 0 failed; 0 ignored", "0 passed; 0 failed; 1 ignored")), 2, 0, `the run inside ${INSTALL} is not green`],
    [without("0 tests", INNER.replace("1 passed", "0 passed")), 2, 0, `the run inside ${INSTALL} is not green`],
    [exchanged(GREEN, INNER, ""), 2, 0, "the run did not come to its end"],
    // What was printed until then has one summary, of the one case that was asked for.
    [cut, 1, 0, "the run did not come to its end"],
    [OUTER, 2, 0, "has a summary and no beginning"],
    [exchanged(GREEN, "running 2 tests\n", ""), 1, 0, "2 runs one after the other"],
    [GREEN, 3, 0, "3 cases were asked for, and it ran 2"],
    [GREEN, 1, 0, "1 cases were asked for, and it ran 2"],
    [exchanged(GREEN, OUTER, OUTER.replace("2 passed", "3 passed")), 3, 0, "began with 2 cases, and its summary has 3"],
    [GREEN, 2, 101, "it ended with 101"],
    [GREEN, 2, null, "it ended with null"],
    [RED, 3, 101, "the run is not green"],
    ["", 0, 0, "no run"],
  ]
  for (const [out, expected, exit, because] of refused) {
    expect(summaryProblems(out, expected, exit).join("; ")).toContain(because)
    expect(checkSummary(out, expected, exit)).toBeFalse()
  }
})

// Red before: only the numbers of a summary were added up, so a child that says nothing of its case, or that it failed, was green by its summary.
test("every run is held to its own cases, also one inside another", () => {
  const [inner, outer] = [`the run inside ${INSTALL} says something else of its cases than its summary`, "the run says something else of its cases than its summary"]
  const refused: [string, string, string][] = [
    [without("1 test"), inner, "incomplete"],
    [within("FAILED"), inner, "FAILED"],
    [within("ignored"), inner, "incomplete"],
    [within(""), inner, "incomplete"],
    [within("ok", INNER_RED), inner, "FAILED"],
    [within("FAILED", INNER.replace("1 passed; 0 failed", "0 passed; 1 failed")), inner, "FAILED"],
    [exchanged(GREEN, `test ${ONCE} ... ok`, ""), outer, "ok"],
    [exchanged(GREEN, `test ${ONCE} ... ok`, `test ${ONCE} ... FAILED`), outer, "ok"],
  ]
  for (const [out, because, became] of refused) {
    expect(wholeRun(out).problems).toEqual([because])
    expect(checkSummary(out, 2, 0)).toBeFalse()
    // The case around it is none that passed, for everybody who asks for it by its name.
    expect(outcomes(out).get(INSTALL)).toBe(became)
    expect(verdict(INSTALL, out).status).toBe(became === "ok" ? "passed" : "failed")
  }
  expect(wholeRun(exchanged(GREEN, `test ${ONCE} ... ok`, `test ${INSTALL} ... ok`)).problems).toEqual([outer])
  // A run inside that belongs to no case is nobody's proof.
  expect(wholeRun(exchanged(GREEN, `test ${ONCE} ... ok`, `test ${ONCE} ... ok\nrunning 1 test\ntest other ... ok\n\n${INNER}`)).problems).toEqual(["the run has a run inside it that is of no case"])
  expect([INSTALL, ONCE].map((scene) => verdict(scene, GREEN))).toEqual([{ status: "passed" }, { status: "passed" }])
})

const counted = (item: string, scene: string): Observation => ({
  ...OBSERVED.find((one) => one.item === item)!, scene: `codepuppy-desktop/tests/scenarios/packaged_permissions.rs::${scene}`,
})
const GREEN_RUN: Kept = {
  candidate: CANDIDATE, run: { id: RUN.id, testProgramSha256: RUN.testProgramSha256, exit: 0, problems: [] }, scenes: [ONCE, INSTALL],
  observations: [counted("install", INSTALL), counted("once", ONCE)], printed: { stdout: GREEN, stderr: "" },
}
const RED_RUN: Kept = { ...GREEN_RUN, run: { ...GREEN_RUN.run, exit: 101 }, scenes: [ONCE, STALE, INSTALL], observations: [counted("staleChild", STALE)], printed: { stdout: RED, stderr: "" } }
const verdicts = (kept: Kept) => Object.fromEntries(judged(kept).scenes.map(({ scene, verdict }) => [scene, verdict]))
/** What is said of `GREEN_RUN` once `change` was made to it: of all, of the installation, and why. */
const says = (change: (kept: Kept) => void) => {
  const kept = structuredClone(GREEN_RUN)
  change(kept)
  const { status, scenes, problems, lacks } = judged(kept)
  return [status, scenes.find(({ scene }) => scene === INSTALL)?.verdict, [...problems, ...lacks, ...scenes.flatMap(({ because }) => because)].join("; ")]
}

// Red before: nobody but a reader told these two runs apart.
test("scenes played by their names are judged by what was printed, how it ended and what they counted", () => {
  const green = judged(GREEN_RUN)
  expect([green.status, verdicts(GREEN_RUN)]).toEqual(["passed", { [ONCE]: "passed", [INSTALL]: "passed" }])
  expect([green.outer?.summary?.passed, green.inner.map(({ within, summary }) => [within, summary?.passed])]).toEqual([2, [[INSTALL, 1]]])
  expect([judged(RED_RUN).status, verdicts(RED_RUN)]).toEqual(["failed", { [ONCE]: "failed", [STALE]: "passed", [INSTALL]: "failed" }])

  // Its own case says ok, and what it started says otherwise, or two things at once.
  expect(says((kept) => (kept.printed.stdout = within("FAILED", INNER_RED)))).toEqual(["failed", "failed", "a run inside it failed"])
  for (const stdout of [within("FAILED"), without("1 test")]) {
    expect(says((kept) => (kept.printed.stdout = stdout))).toEqual(["invalid", "unknown", expect.stringContaining(`the run inside ${INSTALL} says something else of its cases than its summary`)])
  }
  expect(says((kept) => (kept.observations[0]!.facts["install.runs"] = 2))).toEqual(["failed", "failed", expect.stringContaining("install.runs：应为 1，实为 2")])
  // Nothing is known of a run that was not whole, was of other scenes or ended otherwise.
  expect(says((kept) => (kept.printed.stdout = exchanged(GREEN, OUTER, "")))).toEqual(["invalid", "unknown", expect.stringContaining("the run did not come to its end")])
  expect(says((kept) => kept.scenes.push(STALE))).toEqual(["invalid", "unknown", expect.stringContaining("were asked for")])
  expect(says((kept) => (kept.run.exit = 101))).toEqual(["invalid", "unknown", expect.stringContaining("it ended with 101, and its summary says ok")])
  expect(says((kept) => (kept.printed.stdout = exchanged(GREEN, `test ${ONCE} ... ok`, `test ${ONCE} ... `)))).toEqual(["invalid", "unknown", expect.stringContaining("the run says something else of its cases than its summary")])
  // Facts of another run, none at all, and what went wrong beside the scenes.
  expect(says((kept) => (kept.observations[0]!.run = "run-0"))).toEqual(["invalid", "unknown", expect.stringContaining("install/ask-ask was counted in another run")])
  expect(says((kept) => kept.observations.shift())).toEqual(["partial", "unknown", expect.stringContaining("it did not count once for install/ask-ask")])
  expect(says((kept) => kept.run.problems.push("opened a file of the developer"))).toEqual(["invalid", "passed", "opened a file of the developer"])
  // A scene that items name has to have counted for each of them.
  const steps = OBSERVED.filter(({ item }) => item === "steps")
  const ofSteps = (observations: Observation[]): Kept => {
    const scene = steps[0]!.scene.split("::")[1]!
    return { ...GREEN_RUN, scenes: [scene], observations, printed: { stdout: ["running 1 test", `test ${scene} ... ok`, "", INNER, ""].join("\n"), stderr: "" } }
  }
  expect(steps.length).toBeGreaterThan(1)
  expect(judged(ofSteps(steps)).status).toBe("passed")
  expect(judged(ofSteps(steps.slice(1)))).toMatchObject({ status: "partial", scenes: [{ verdict: "unknown", because: [`it did not count once for ${keyOf(steps[0]!)}`] }] })
  // A run of no certain package is no pass, whatever it says.
  for (const name of ["sourceCommit", "bundleSha256", "platform"] as const) expect(says((kept) => delete kept.candidate[name])).toEqual(["partial", "passed", name])
  expect(says((kept) => delete kept.run.testProgramSha256)).toEqual(["partial", "passed", "testProgramSha256"])
  expect(says((kept) => delete kept.run.exit)).toEqual(["partial", "unknown", expect.stringContaining("exit")])
  expect(says((kept) => delete kept.printed.stdout)).toEqual(["partial", "unknown", expect.stringContaining("stdout")])
  expect(says((kept) => delete kept.printed.stderr)).toEqual(["partial", "passed", "stderr"])
})

// Red before: an observation counted as soon as some scene that was asked for had left it, as often as it was there and for whatever item.
test("an observation counts once, and only in the scene of its item", () => {
  expect(says((kept) => kept.observations.push(kept.observations[0]!))).toEqual(["invalid", "unknown", expect.stringContaining("install/ask-ask was counted twice")])
  const exchangedScenes = says((kept) => {
    const [install, once] = kept.observations as [Observation, Observation]
    ;[install.scene, once.scene] = [once.scene, install.scene]
  })
  expect(exchangedScenes).toEqual(["invalid", "unknown", expect.stringContaining(`install/ask-ask was counted by codepuppy-desktop/tests/scenarios/packaged_permissions.rs::${ONCE}, which is not its scene`)])
  expect(exchangedScenes[2]).toContain(`once/unsandboxed-unsandboxed was counted by codepuppy-desktop/tests/scenarios/packaged_permissions.rs::${INSTALL}, which is not its scene`)
  // Of another scene of this program, and of a pair of modes nobody asks of this one.
  expect(says((kept) => kept.observations.push(counted("staleChild", ONCE)))).toEqual(["invalid", "passed", expect.stringContaining("staleChild/unsandboxed-read was counted by")])
  expect(says((kept) => (kept.observations[0]!.to = "read"))).toEqual(["invalid", "unknown", expect.stringContaining("install/ask-read was counted by")])
  // Every scene that counts for something is found with its items, also where the expectations name none for it.
  for (const program of PROGRAMS) expect(testsOf(program).filter((scene) => itemsOfScene(scene, program).length === 0)).toEqual([])
  expect(itemsOfScene(IN_DOCKER).map(keyOf)).toEqual(["container/unsandboxed-unsandboxed"])
  for (const [id, { scene }] of Object.entries(EXPECTATIONS.scenes)) {
    const [file, name] = scene?.split("::") ?? []
    const program = PROGRAMS.find((one) => file?.endsWith(`/${one}.rs`))
    if (program) expect([...new Set(itemsOfScene(name!, program).map((item) => item.scene.id))]).toEqual([id])
  }
})

const inAFolder = <T>(use: (folder: string) => T): T => {
  const folder = mkdtempSync(join(tmpdir(), "permission-scenes-"))
  try {
    return use(folder)
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}

// Red before: what a program printed was kept only where the run was not green, and then inside the record.
test("a run is kept as it was printed, and judged again without a change to what was kept", () => inAFolder((folder) => {
  const { printed: _, ...run } = GREEN_RUN
  const printed = { stdout: GREEN, stderr: "a warning\n" }
  const record = keep(folder, run, printed)
  expect([record.status, record.candidate.sourceCommit, record.run.exit]).toEqual(["passed", CANDIDATE.sourceCommit, 0])
  // Whether an item names these scenes by now is said as it is.
  const named = Object.values(EXPECTATIONS.scenes).map(({ scene }) => scene?.split("::")[1])
  expect(record.notInExpectations).toEqual(run.scenes.filter((scene) => !named.includes(scene)))
  for (const [stream, { file, sha256 }] of Object.entries(record.output!)) {
    expect(readFileSync(join(folder, file), "utf8")).toBe(printed[stream as keyof typeof printed])
    expect(sha256).toBe(hash(printed[stream as keyof typeof printed]))
  }
  expect(isKept(folder)).toBeTrue()
  expect(() => keep(folder, run, printed)).toThrow()

  const kept = readdirSync(folder).map((file) => [file, hash(readFileSync(join(folder, file)))])
  const again = [replay(folder), replay(folder)]
  expect(again.map((one) => [one.record.status, one.record.replayOf?.["permission-scenes.json"]])).toEqual(Array(2).fill(["passed", hash(readFileSync(join(folder, "permission-scenes.json")))]))
  expect(new Set(again.map((one) => one.file)).size).toBe(2)
  for (const [file, digest] of kept) expect(hash(readFileSync(join(folder, file!)))).toBe(digest!)
}))

/** What a replay says of `GREEN_RUN` once `change` was made to what was kept of it, held to `candidate` where that is given. */
const changed = (change: (record: SceneRecord, folder: string) => void, candidate?: typeof CANDIDATE) => inAFolder((folder) => {
  const { printed: _, ...run } = GREEN_RUN
  const file = join(folder, SCENES_FILE)
  const record: SceneRecord = structuredClone(keep(folder, run, { stdout: GREEN, stderr: "a warning\n" }))
  change(record, folder)
  writeFileSync(file, JSON.stringify(record))
  const { status, problems, lacks } = replay(folder, candidate).record
  return { status, problems, lacks }
})
/** The same of a record that is whole in itself all the same. */
const changedWhole = (change: (record: SceneRecord) => void, candidate?: typeof CANDIDATE) => changed((record) => {
  change(record)
  record.bound = boundTo(record)
}, candidate)

// Red before: only the digest of `stdout` was looked at. The fields of the package had to be there and could say anything, and the package named
// in the command was read by nobody.
test("a run that is judged again is still the one of its package, with all it printed", () => {
  expect(changed(() => {})).toEqual({ status: "passed", problems: [], lacks: [] })
  const isAnother: ReturnType<typeof changed> = { status: "invalid", problems: ["the record is not that of its run: something in it is another than it was"], lacks: [] }
  for (const name of ["bundleSha256", "sourceCommit", "platform", "buildId", "node"] as const) expect(changed((record) => Object.assign(record.candidate, { [name]: "another" }))).toEqual(isAnother)
  expect(changed((record) => (record.run.testProgramSha256 = "0".repeat(64)))).toEqual(isAnother)
  expect(changed((record) => (record.observations[0]!.facts["install.runs"] = 2)).status).toBe("invalid")
  expect(changed((record) => delete record.candidate.bundleSha256)).toEqual({ ...isAnother, lacks: ["bundleSha256"] })
  expect(changed((record) => delete record.bound)).toEqual({ status: "partial", problems: [], lacks: ["bound"] })

  for (const stream of ["stdout", "stderr"] as const) {
    const file = `permission-scenes.${stream}.txt`
    expect(changed((_, folder) => writeFileSync(join(folder, file), "something else\n"))).toEqual({ status: "invalid", problems: [`${file} is not what the record was made from`], lacks: [stream] })
    expect(changed((_, folder) => rmSync(join(folder, file)))).toEqual({ status: "partial", problems: [], lacks: [stream] })
  }

  // What it was judged by.
  expect(changedWhole((record) => (record.inputs.expectations = "0".repeat(64)))).toEqual({ status: "invalid", problems: ["the run was made with another expectations"], lacks: [] })
  expect(changedWhole((record) => delete record.inputs.matrix)).toEqual({ status: "partial", problems: [], lacks: ["inputs"] })

  // The package somebody holds it to.
  expect(changed(() => {}, CANDIDATE)).toEqual({ status: "passed", problems: [], lacks: [] })
  const [bundleSha256, engineManifestSha256] = ["2".repeat(64), "3".repeat(64)]
  expect(changed(() => {}, { ...CANDIDATE, bundleSha256, engineManifestSha256 })).toEqual({ status: "invalid", lacks: [], problems: [
    `the run is of another package: bundleSha256 ${CANDIDATE.bundleSha256}, not ${bundleSha256}`,
    `the run is of another package: engineManifestSha256 ${CANDIDATE.engineManifestSha256}, not ${engineManifestSha256}`,
  ] })
  expect(changedWhole((record) => delete record.candidate.engineManifestSha256, CANDIDATE)).toEqual({ status: "partial", problems: [], lacks: ["engineManifestSha256"] })
})

// Red before: what the player says of any red run stood among the problems, so a contradiction could not come before a scene that failed.
test("a red run is kept as one that failed, and as an invalid one once something else went wrong", () => {
  const kept = (...problems: string[]) => inAFolder((folder) => {
    const { printed: _, ...run } = RED_RUN
    return keep(folder, { ...run, run: { ...run.run, problems } }, { stdout: RED, stderr: "" })
  })
  const told = `packaged_permissions ended with 101 (it ended with 101; the run is not green):\n${RED}`
  expect(kept(told)).toMatchObject({ status: "failed", problems: [], run: { problems: [] } })
  expect(kept(told, "opened a file of the developer")).toMatchObject({ status: "invalid", problems: ["opened a file of the developer"] })
})

// Red before: the record of a run by names said `revision: null`, and it was a pass once somebody had read it.
test("a run that names no revision says so when it is judged again, and is no pass", () => {
  const byName = ({ run, scenes, observations, printed }: Kept) => ({
    schemaVersion: 1, evidence: "permission-scenes-by-name", buildId: "native267", revision: null, run: run.id, scenes, facts: observations,
    problems: [`packaged_permissions ended with ${run.exit}:\n${printed.stdout}`],
  })
  const judgedAgain = (kept: Kept, problems = byName(kept).problems, facts = kept.observations) => inAFolder((folder) => {
    mkdirSync(join(folder, "facts"))
    for (const one of facts) writeFileSync(join(folder, "facts", `${keyOf(one).replace("/", ".")}.json`), JSON.stringify(one))
    writeFileSync(join(folder, "by-name.json"), JSON.stringify({ ...byName(kept), problems }))
    const { record } = replay(folder)
    expect(Object.keys(record.replayOf!)).toHaveLength(1 + facts.length)
    return record
  })
  const missing = ["platform", "sourceCommit", "bundleSha256", "testProgramSha256", "bound", "inputs"]
  expect(judgedAgain(GREEN_RUN)).toMatchObject({ status: "partial", lacks: missing, problems: [], scenes: [{ scene: ONCE, verdict: "passed" }, { scene: INSTALL, verdict: "passed" }] })
  expect(sceneSummary(judgedAgain(GREEN_RUN))).toContain(`lacks ${missing.join(", ")}`)
  expect(judgedAgain(RED_RUN)).toMatchObject({
    status: "failed", lacks: missing, problems: [], scenes: [{ scene: ONCE, verdict: "failed" }, { scene: STALE, verdict: "passed" }, { scene: INSTALL, verdict: "failed" }],
  })
  // It kept what was printed only where the player had something to say.
  expect(judgedAgain(GREEN_RUN, [])).toMatchObject({ status: "partial", lacks: expect.arrayContaining(["stdout", "stderr", "exit"]) })
  expect(judgedAgain(GREEN_RUN, undefined, [])).toMatchObject({ status: "invalid", problems: ["the facts beside the record are not those in it"] })
})

// Red before: such a name was played, and came to a run of nothing.
test("a scene the program does not have is refused by its name", () => {
  expect(scenesNamed([ONCE, INSTALL, ONCE])).toEqual({ program: "packaged_permissions", scenes: [ONCE, INSTALL] })
  expect(() => scenesNamed([ONCE, "a_scene_nobody_wrote"])).toThrow("packaged_permissions has no scene a_scene_nobody_wrote")
  expect(() => scenesNamed([HOME, ONCE])).toThrow(`packaged_connections has no scene ${ONCE}`)
})

// Red before: the scenes of the connections could be played by no name, so what stood for a run of them said neither which program it was nor how it ended.
test("a run of the connections is kept and judged as one of the permissions is, under its own program", () => inAFolder((folder) => {
  const program = "packaged_connections" as const
  expect(scenesNamed([HOME])).toEqual({ program, scenes: [HOME] })
  const seen: Observation = { ...counted("home", HOME), scene: `codepuppy-desktop/tests/scenarios/${program}.rs::${HOME}` }
  const kept = { ...GREEN_RUN, program, scenes: [HOME], observations: [seen] }
  const printed = { stdout: ["running 1 test", `test ${HOME} ... ok`, "", "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 30 filtered out; finished in 1.00s", ""].join("\n"), stderr: "" }
  const record = keep(folder, kept, printed)
  expect([record.status, record.program, record.run.exit, record.run.testProgramSha256]).toEqual(["passed", program, 0, GREEN_RUN.run.testProgramSha256!])
  expect(replay(folder).record.status).toBe("passed")
  // The same run under the other program is none of its own, and what another program ended with is no word about it.
  expect(judged({ ...kept, program: "packaged_permissions", printed })).toMatchObject({ status: "invalid", problems: [expect.stringContaining("which was not asked for")] })
  expect(judged({ ...kept, printed, run: { ...kept.run, exit: 101 } })).toMatchObject({ status: "invalid", scenes: [{ verdict: "unknown" }] })
}))

// Red before: its program was told nothing of whoever starts it, so the scene could not go beyond its first line on any computer.
test("a scene that uses the Docker of this computer is told its image and nothing else, and is blocked without it", () => {
  const variable = NAMED[IN_DOCKER]!
  const image = `someone/calendar@sha256:${"a".repeat(64)}`
  const given = { [variable]: image, DOCKER_HOST: "tcp://192.0.2.1:2375", HOME: "/Users/somebody" }
  expect(toldTo([ONCE, IN_DOCKER], given)).toEqual({ [variable]: image })
  expect(toldTo([ONCE], given)).toEqual({})
  for (const nameless of [{}, { [variable]: "" }, { DOCKER_HOST: given.DOCKER_HOST }]) {
    expect(() => toldTo([ONCE, IN_DOCKER], nameless)).toThrow(`environment-blocked: ${IN_DOCKER}`)
  }
  // It is a scene of the program, which reads that very variable, and left out by itself it is blocked as well.
  expect(scenesNamed(Object.keys(NAMED)).scenes).toEqual(Object.keys(NAMED))
  const [scenes, docker] = ["scenarios/packaged_permissions.rs", "support/real_docker.rs"].map((file) => readFileSync(join(repository, "codepuppy-desktop/tests", file), "utf8"))
  expect(docker).toContain(`pub const IMAGE: &str = "${variable}";`)
  const why = new RegExp(`#\\[ignore = "([^"]+)"\\]\\nfn ${IN_DOCKER}\\(`).exec(scenes!)?.[1]
  expect(why).toStartWith("environment-blocked: ")
  const out = ["running 1 test", `test ${IN_DOCKER} ... ignored, ${why}`, "", "test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s"].join("\n")
  expect(verdict(IN_DOCKER, out)).toEqual({ status: "environment-blocked", reason: why! })
})
