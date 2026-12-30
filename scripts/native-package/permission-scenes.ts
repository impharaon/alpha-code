// Scenes of the permissions that were played by their names (`verify-permissions.ts --scene`), and what that came to.
//
// The conclusion rests on what was kept of the run and on nothing else: what the test program printed, how it ended and what the scenes
// counted. So a kept run is judged again (`--replay`) as a new one is, without starting anything, and nobody has to read an output. What a
// scene has to count for its item stands in `permission-expectations.json`. The scene of an item stands there too: the record says which of
// the played ones that file does not name, for no item of the matrix rests on those.
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { hash } from "./evidence/journal"
import { inside, isGreen, type TestRun, wholeRun } from "./evidence/runner"
import { differences, EXPECTATIONS, factsOf, inputsOf, itemsOf, keyOf, MATRIX, type Observation, type Package, SCHEMA } from "./permissions"

/** The test program whose scenes these are. */
export const PROGRAM = "packaged_permissions"
export const SCENES_FILE = "permission-scenes.json"
const OUTPUT = { stdout: "permission-scenes.stdout.txt", stderr: "permission-scenes.stderr.txt" }
const EVIDENCE = "permission-scenes-by-name"

/** What was kept of a run. What nobody wrote down is not there. */
export interface Kept {
  candidate: Partial<Package>
  /** `problems` is what went wrong beside the scenes, such as a file of the developer that was opened. */
  run: { id?: string; testProgramSha256?: string; exit?: number | null; problems: string[] }
  scenes: string[]
  observations: Observation[]
  /** What the test program printed. */
  said?: string
}
interface SceneVerdict {
  scene: string
  verdict: "passed" | "failed" | "unknown"
  /** The items it counted for. */
  counted: string[]
  /** Why it did not pass. */
  because: string[]
}
type RunSaid = Omit<TestRun, "inner">
export interface SceneRecord extends Omit<Kept, "said" | "scenes"> {
  schemaVersion: 2
  evidence: typeof EVIDENCE
  checkedAt: string
  /** `invalid` where something does not hold together, `partial` where something is missing. Neither is a pass. */
  status: "passed" | "failed" | "invalid" | "partial"
  scenes: SceneVerdict[]
  /** The run of the test program, and apart from it every run a scene started inside it. */
  outer?: RunSaid
  inner: RunSaid[]
  problems: string[]
  lacks: string[]
  inputs: Record<string, string>
  /** The played scenes that `permission-expectations.json` names for no item. */
  notInExpectations: string[]
  /** What the test program printed, as files beside the record. */
  output?: Record<keyof typeof OUTPUT, { file: string; sha256: string }>
  /** Every file a replay was made from, with its digest. */
  replayOf?: Record<string, string>
}

const sourceOf = (scene: string) => `codepuppy-desktop/tests/scenarios/${PROGRAM}.rs::${scene}`
const alone = ({ inner: _, ...run }: TestRun): RunSaid => run

/** Why nothing can be told by what the program printed: it is not one whole run of these scenes that ended as it says. */
function unreadable({ scenes, run }: Kept, { outer, problems }: ReturnType<typeof wholeRun>): string[] {
  if (!outer?.summary || problems.length > 0) return problems
  const { result, passed, failed, ignored } = outer.summary
  const names = outer.cases.map(({ name }) => name)
  const became = ["ok", "FAILED", "ignored"].map((word) => outer.cases.filter((one) => one.became === word).length)
  return [
    ...(run.exit === undefined || run.exit === (result === "ok" ? 0 : 101) ? [] : [`it ended with ${run.exit}, and its summary says ${result}`]),
    ...(isDeepStrictEqual(names.toSorted(), scenes.toSorted()) ? [] : [`it ran ${names.join(", ")}, and ${scenes.join(", ")} were asked for`]),
    ...(isDeepStrictEqual(became, [passed, failed, ignored]) ? [] : ["what it says of each case does not come to its summary"]),
    ...(outer.inner.every(({ within }) => within) ? [] : ["a run inside it is of no case"]),
  ]
}

/** What `kept` says of every scene, what does not hold together in it, and what it lacks to say it of a certain package. */
export function judged(kept: Kept): Pick<SceneRecord, "status" | "scenes" | "outer" | "inner" | "problems" | "lacks"> {
  const { candidate, run, scenes, observations, said } = kept
  const { platform, sourceCommit, bundleSha256 } = candidate
  const needed = { platform, sourceCommit, bundleSha256, testProgramSha256: run.testProgramSha256, run: run.id, scenes: scenes.length, output: said }
  const lacks = [...Object.entries(needed).flatMap(([name, known]) => (known ? [] : [name])), ...(run.exit === undefined ? ["exit"] : [])]

  const whole = said ? wholeRun(said) : { problems: [] }
  const { outer } = whole
  const garbled = unreadable(kept, whole)
  const items = new Map(itemsOf(MATRIX, EXPECTATIONS).map((item) => [keyOf(item), item]))
  const strange = observations.flatMap((one) => [
    ...(one.run === run.id ? [] : [`${keyOf(one)} was counted in another run`]),
    ...(scenes.some((scene) => sourceOf(scene) === one.scene) ? [] : [`${keyOf(one)} was counted by ${one.scene}, which was not asked for`]),
    ...(items.has(keyOf(one)) ? [] : [`${keyOf(one)} is no item`]),
  ])
  const problems = [...run.problems, ...garbled, ...strange]

  const verdictOf = (scene: string): SceneVerdict => {
    const own = observations.filter((one) => one.scene === sourceOf(scene) && one.run === run.id && items.has(keyOf(one)))
    const says = (verdict: SceneVerdict["verdict"], ...because: string[]) => ({ scene, verdict, counted: own.map(keyOf), because })
    if (!outer || garbled.length > 0 || run.exit === undefined) return says("unknown", "how the run went is not known")
    const { became } = outer.cases.find(({ name }) => name === scene)!
    if (became !== "ok") return says(became === "FAILED" ? "failed" : "unknown", `the program says ${became}`)
    const within = outer.inner.filter((one) => one.within === scene).flatMap((one) => [one, ...inside(one)])
    if (within.some((one) => one.summary?.result !== "ok")) return says("failed", "a run inside it failed")
    if (!within.every(isGreen)) return says("unknown", "a run inside it left cases out, or had none")
    const wrong = own.flatMap((one) => differences(factsOf(items.get(keyOf(one))!, EXPECTATIONS), one.facts).map((difference) => `${keyOf(one)} ${difference}`))
    if (wrong.length > 0) return says("failed", ...wrong)
    // Where items name this scene, it has to have counted for each of them.
    const uncounted = [...items].flatMap(([key, item]) => (EXPECTATIONS.scenes[item.scene.id]!.scene === sourceOf(scene) && !own.some((one) => keyOf(one) === key) ? [key] : []))
    return own.length > 0 && uncounted.length === 0 ? says("passed") : says("unknown", ["it left no facts", ...uncounted].join(" "))
  }
  const verdicts = scenes.map(verdictOf)
  const any = (verdict: SceneVerdict["verdict"]) => verdicts.some((one) => one.verdict === verdict)
  const status = any("failed") ? "failed" : problems.length > 0 ? "invalid" : lacks.length > 0 || any("unknown") ? "partial" : "passed"
  return { status, scenes: verdicts, ...(outer ? { outer: alone(outer) } : {}), inner: outer ? inside(outer).map(alone) : [], problems, lacks }
}

function recordOf(kept: Kept, output: SceneRecord["output"], replayOf?: SceneRecord["replayOf"]): SceneRecord {
  const { candidate, run, observations, scenes } = kept
  const named = new Set(Object.values(EXPECTATIONS.scenes).map(({ scene }) => scene))
  return {
    schemaVersion: 2, evidence: EVIDENCE, checkedAt: new Date().toISOString(), candidate, run, ...judged(kept), observations,
    inputs: inputsOf(MATRIX, SCHEMA, EXPECTATIONS), notInExpectations: scenes.filter((scene) => !named.has(sourceOf(scene))),
    ...(output ? { output } : {}), ...(replayOf ? { replayOf } : {}),
  }
}
/** Nothing that was kept is ever written over. */
const write = (folder: string, file: string, text: string) => writeFileSync(join(folder, file), text, { flag: "wx" })
const writeRecord = (folder: string, file: string, record: SceneRecord) => write(folder, file, `${JSON.stringify(record, null, 2)}\n`)

/** Whether a run was kept in `folder`. */
export const isKept = (folder: string) => [SCENES_FILE, ...Object.values(OUTPUT)].some((file) => existsSync(join(folder, file)))

/** Keeps a run in `folder`: what its program printed as it is, and the record. */
export function keep(folder: string, kept: Omit<Kept, "said">, printed: Record<keyof typeof OUTPUT, string>): SceneRecord {
  for (const stream of ["stdout", "stderr"] as const) write(folder, OUTPUT[stream], printed[stream])
  const of = (stream: keyof typeof OUTPUT) => ({ file: OUTPUT[stream], sha256: hash(printed[stream]) })
  // The player tells of a run that is not green with all that was printed. That is in the files.
  const problems = kept.run.problems.map((problem) => problem.replace(`${printed.stdout}${printed.stderr}`, () => `see ${OUTPUT.stdout}`))
  const record = recordOf({ ...kept, run: { ...kept.run, problems }, said: printed.stdout }, { stdout: of("stdout"), stderr: of("stderr") })
  writeRecord(folder, SCENES_FILE, record)
  return record
}

/** What `folder` keeps of a run, by `read`, which gives a file of it. */
function keptIn(folder: string, read: (file: string) => string): { kept: Kept; output?: SceneRecord["output"] } {
  if (existsSync(join(folder, SCENES_FILE))) {
    const { candidate, run, scenes, observations, output }: SceneRecord = JSON.parse(read(SCENES_FILE))
    const { file, sha256 } = output!.stdout
    const said = existsSync(join(folder, file)) ? read(file) : undefined
    const changed = said === undefined || hash(said) === sha256 ? [] : [`${file} is not what the record was made from`]
    return { kept: { candidate, run: { ...run, problems: [...run.problems, ...changed] }, scenes: scenes.map(({ scene }) => scene), observations, said }, output }
  }
  // How the two runs of 29 December were written down. What the program printed stands in the first problem, after how it ended: its output,
  // and then its errors.
  const old: { buildId: string; revision: string | null; run: string; scenes: string[]; facts: Observation[]; problems: string[] } = JSON.parse(read("by-name.json"))
  const [, exit, said] = new RegExp(`^${PROGRAM} ended with (\\d+|null):\\n([^]*)$`).exec(old.problems[0] ?? "") ?? []
  const counted = existsSync(join(folder, "facts")) ? readdirSync(join(folder, "facts")).toSorted().map((file) => JSON.parse(read(join("facts", file)))) : []
  const problems = [...old.problems.slice(said === undefined ? 0 : 1), ...(isDeepStrictEqual(counted, old.facts) ? [] : ["the facts beside the record are not those in it"])]
  const candidate = { buildId: old.buildId, ...(old.revision ? { sourceCommit: old.revision } : {}) }
  const run = { id: old.run, ...(exit === undefined ? {} : { exit: exit === "null" ? null : Number(exit) }), problems }
  return { kept: { candidate, run, scenes: old.scenes, observations: old.facts, said } }
}

const REPLAY = SCENES_FILE.replace(".json", ".replay-")
/** Judges the run that is kept in `folder` once more and writes that down beside it. What was there stays as it is. */
export function replay(folder: string): { file: string; record: SceneRecord } {
  const digests: Record<string, string> = {}
  const { kept, output } = keptIn(folder, (file) => {
    const raw = readFileSync(join(folder, file))
    digests[file] = hash(raw)
    return raw.toString()
  })
  const record = recordOf(kept, output, digests)
  const file = `${REPLAY}${readdirSync(folder).filter((name) => name.startsWith(REPLAY)).length + 1}.json`
  writeRecord(folder, file, record)
  return { file: join(folder, file), record }
}

export function sceneSummary({ status, scenes, run, outer, inner, problems, lacks }: SceneRecord) {
  const count = ({ begun, summary }: RunSaid) => `${summary?.passed} passed and ${summary?.failed} failed of ${begun}`
  return [
    `${status}, exit ${run.exit}${outer ? `, ${count(outer)}` : ""}`,
    ...inner.map((one) => `  inside ${one.within}: ${count(one)}`),
    ...scenes.map(({ scene, verdict, because }) => `  ${verdict} ${scene}${because.length > 0 ? `: ${because.join("; ")}` : ""}`),
    ...(lacks.length > 0 ? [`  lacks ${lacks.join(", ")}`] : []),
    ...problems.map((problem) => `  ${problem}`),
  ].join("\n")
}
