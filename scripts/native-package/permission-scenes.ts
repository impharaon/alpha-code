// Scenes of the permissions that were played by their names (`verify-permissions.ts --scene`), and what that came to.
//
// The conclusion rests on what was kept of the run and on nothing else: what the test program printed, how it ended and what the scenes
// counted. So a kept run is judged again (`--replay`) as a new one is, without starting anything, and nobody has to read an output. What a
// scene has to count for its item stands in `permission-expectations.json`. The scene of an item stands there too: the record says which of
// the played ones that file does not name, for no item of the matrix rests on those.
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { repository } from "./engine-runtime"
import { hash } from "./evidence/journal"
import { casesIn, inside, type TestRun, wholeRun } from "./evidence/runner"
import { anotherPackage, differences, EXPECTATIONS, factsOf, inputsOf, itemsOf, keyOf, MATRIX, type Observation, type Package, SCHEMA } from "./permissions"

/** The test programs whose scenes these are. A run is of one of them: it is one program, which prints once and ends once. */
export const PROGRAMS = ["packaged_permissions", "packaged_connections"] as const
export type Program = (typeof PROGRAMS)[number]
export const SCENES_FILE = "permission-scenes.json"
const sourceIn = (program: Program) => `codepuppy-desktop/tests/scenarios/${program}.rs`
const OUTPUT = { stdout: "permission-scenes.stdout.txt", stderr: "permission-scenes.stderr.txt" }
const EVIDENCE = "permission-scenes-by-name"
type Printed = Record<keyof typeof OUTPUT, string>

/** What was kept of a run. What nobody wrote down is not there. */
export interface Kept {
  /** Records from before there were two do not say it. Theirs is the first one. */
  program?: Program
  candidate: Partial<Package>
  /** `problems` is what went wrong beside the scenes, such as a file of the developer that was opened. */
  run: { id?: string; testProgramSha256?: string; exit?: number | null; problems: string[] }
  scenes: string[]
  observations: Observation[]
  /** What the test program printed. */
  printed: Partial<Printed>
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
export interface SceneRecord extends Omit<Kept, "printed" | "scenes"> {
  schemaVersion: 2
  evidence: typeof EVIDENCE
  checkedAt: string
  /** `invalid` where something contradicts something else, `partial` where something is missing. Neither is a pass. */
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
  output?: Record<keyof Printed, { file: string; sha256: string }>
  /** `boundTo` this record, as the run ended. */
  bound?: string
  /** Every file a replay was made from, with its digest. */
  replayOf?: Record<string, string>
}

const sourceOf = (program: Program, scene: string) => `${sourceIn(program)}::${scene}`
const alone = ({ inner: _, ...run }: TestRun): RunSaid => run

/** What a run was played on and all it left, in one digest. A record in which one of these is another one is not the record of its run. */
export const boundTo = ({ program, candidate, run, scenes, observations, inputs, output }: SceneRecord) =>
  hash(JSON.stringify({ program, candidate, run, scenes: scenes.map(({ scene }) => scene), observations, inputs, output }))

/** Every item `scene` counts for. Its own source is where a scene and its item stand side by side: the expectations do not name all of them. */
export function itemsOfScene(scene: string, program: Program = PROGRAMS[0]) {
  const body = new RegExp(`^fn ${scene}\\([^]*?^}$`, "m").exec(readFileSync(join(repository, sourceIn(program)), "utf8"))?.[0] ?? ""
  const ids = new Set([...body.matchAll(/\b(?:counted|too_late)\(\s*(?:"\w+"|\w+),\s*"(\w+)"/g)].map((call) => call[1]!))
  return itemsOf(MATRIX, EXPECTATIONS).filter((item) => ids.has(item.scene.id))
}

/** Why nothing can be told by what the program printed: it is not one whole run of these scenes that ended as it says. */
function unreadable({ scenes, run }: Kept, { outer, problems }: ReturnType<typeof wholeRun>): string[] {
  if (!outer?.summary || problems.length > 0) return problems
  const { result } = outer.summary
  const names = outer.cases.map(({ name }) => name)
  return [
    ...(run.exit === undefined || run.exit === (result === "ok" ? 0 : 101) ? [] : [`it ended with ${run.exit}, and its summary says ${result}`]),
    ...(isDeepStrictEqual(names.toSorted(), scenes.toSorted()) ? [] : [`it ran ${names.join(", ")}, and ${scenes.join(", ")} were asked for`]),
  ]
}

/** What `kept` says of every scene, what contradicts something else in it, and what it lacks. `reading` is what was found as it was read again. */
export function judged(kept: Kept, reading: Pick<SceneRecord, "problems" | "lacks"> = { problems: [], lacks: [] }): Pick<SceneRecord, "status" | "scenes" | "outer" | "inner" | "problems" | "lacks"> {
  const { program = PROGRAMS[0], candidate, run, scenes, observations, printed } = kept
  const { platform, sourceCommit, bundleSha256 } = candidate
  const needed = { platform, sourceCommit, bundleSha256, testProgramSha256: run.testProgramSha256, run: run.id, scenes: scenes.length }
  const lacks = [
    ...Object.entries(needed).flatMap(([name, known]) => (known ? [] : [name])),
    ...Object.entries({ exit: run.exit, stdout: printed.stdout, stderr: printed.stderr }).flatMap(([name, known]) => (known === undefined ? [name] : [])),
  ]

  const whole = printed.stdout === undefined ? { problems: [] } : wholeRun(printed.stdout)
  const { outer } = whole
  const garbled = unreadable(kept, whole)
  const cases = casesIn(printed.stdout ?? "")
  // An observation is the one of its scene and its item: what is there twice or in the place of another one counts for nobody.
  const due = new Map(scenes.map((scene) => [sourceOf(program, scene), itemsOfScene(scene, program)]))
  const isInPlace = (one: Observation) => !!due.get(one.scene)?.some((item) => keyOf(item) === keyOf(one))
  const strange = observations.flatMap((one, at) => [
    ...(run.id === undefined || one.run === run.id ? [] : [`${keyOf(one)} was counted in another run`]),
    ...(!due.has(one.scene) ? [`${keyOf(one)} was counted by ${one.scene}, which was not asked for`] : isInPlace(one) ? [] : [`${keyOf(one)} was counted by ${one.scene}, which is not its scene`]),
    ...(observations.findIndex((other) => keyOf(other) === keyOf(one)) === at ? [] : [`${keyOf(one)} was counted twice`]),
  ])
  const problems = [...run.problems, ...reading.problems, ...garbled, ...strange]

  const verdictOf = (scene: string): SceneVerdict => {
    const own = observations.filter((one) => one.scene === sourceOf(program, scene) && one.run === run.id && isInPlace(one))
    const says = (verdict: SceneVerdict["verdict"], ...because: string[]) => ({ scene, verdict, counted: own.map(keyOf), because })
    if (!outer || garbled.length > 0 || run.exit === undefined) return says("unknown", "how the run went is not known")
    const { became, why } = cases.find(({ name }) => name === scene)!
    if (became !== "ok") return says(became === "FAILED" ? "failed" : "unknown", why ?? `the program says ${became}`)
    const items = due.get(sourceOf(program, scene))!
    const wrong = items.flatMap((item) => own.filter((one) => keyOf(one) === keyOf(item)).flatMap((one) => differences(factsOf(item, EXPECTATIONS), one.facts).map((difference) => `${keyOf(one)} ${difference}`)))
    if (wrong.length > 0) return says("failed", ...wrong)
    const open = items.map(keyOf).filter((key) => own.filter((one) => keyOf(one) === key).length !== 1)
    if (open.length > 0) return says("unknown", `it did not count once for ${open.join(", ")}`)
    return items.length > 0 ? says("passed") : says("unknown", "it counts for no item")
  }
  const verdicts = scenes.map(verdictOf)
  const any = (verdict: SceneVerdict["verdict"]) => verdicts.some((one) => one.verdict === verdict)
  const missing = [...new Set([...lacks, ...reading.lacks])]
  const status = problems.length > 0 ? "invalid" : any("failed") ? "failed" : missing.length > 0 || any("unknown") ? "partial" : "passed"
  return { status, scenes: verdicts, ...(outer ? { outer: alone(outer) } : {}), inner: outer ? inside(outer).map(alone) : [], problems, lacks: missing }
}

function recordOf(kept: Kept, more: Pick<SceneRecord, "output" | "replayOf">, reading?: Pick<SceneRecord, "problems" | "lacks">): SceneRecord {
  const { program = PROGRAMS[0], candidate, run, observations, scenes } = kept
  const named = new Set(Object.values(EXPECTATIONS.scenes).map(({ scene }) => scene))
  return {
    schemaVersion: 2, evidence: EVIDENCE, checkedAt: new Date().toISOString(), program, candidate, run, ...judged(kept, reading), observations,
    inputs: inputsOf(MATRIX, SCHEMA, EXPECTATIONS), notInExpectations: scenes.filter((scene) => !named.has(sourceOf(program, scene))), ...more,
  }
}
/** Nothing that was kept is ever written over. */
const write = (folder: string, file: string, text: string) => writeFileSync(join(folder, file), text, { flag: "wx" })
const writeRecord = (folder: string, file: string, record: SceneRecord) => write(folder, file, `${JSON.stringify(record, null, 2)}\n`)

/** Whether a run was kept in `folder`. */
export const isKept = (folder: string) => [SCENES_FILE, ...Object.values(OUTPUT)].some((file) => existsSync(join(folder, file)))

/** Keeps a run in `folder`: what its program printed as it is, and the record. */
export function keep(folder: string, kept: Omit<Kept, "printed">, printed: Printed): SceneRecord {
  for (const stream of ["stdout", "stderr"] as const) write(folder, OUTPUT[stream], printed[stream])
  const of = (stream: keyof Printed) => ({ file: OUTPUT[stream], sha256: hash(printed[stream]) })
  // The player tells of a run that is not green with all that was printed. The files have that, and the judgement says what is wrong in it.
  const problems = kept.run.problems.filter((problem) => !problem.startsWith(`${kept.program ?? PROGRAMS[0]} ended with `))
  const made = recordOf({ ...kept, run: { ...kept.run, problems }, printed }, { output: { stdout: of("stdout"), stderr: of("stderr") } })
  const record = { ...made, bound: boundTo(made) }
  writeRecord(folder, SCENES_FILE, record)
  return record
}

/** What `folder` keeps of a run, by `read`, which gives a file of it, and what of it is another than it was or is missing. */
function keptIn(folder: string, read: (file: string) => string): { kept: Kept; output?: SceneRecord["output"]; problems: string[]; lacks: string[] } {
  if (existsSync(join(folder, SCENES_FILE))) {
    const record: SceneRecord = JSON.parse(read(SCENES_FILE))
    const { program, candidate, run, scenes, observations, output, bound } = record
    const printed: Kept["printed"] = {}
    const problems = bound === undefined || bound === boundTo(record) ? [] : ["the record is not that of its run: something in it is another than it was"]
    for (const [stream, { file, sha256 }] of Object.entries(output ?? {})) {
      if (!existsSync(join(folder, file))) continue
      const text = read(file)
      if (hash(text) === sha256) printed[stream as keyof Printed] = text
      else problems.push(`${file} is not what the record was made from`)
    }
    const inputs: Record<string, string> = inputsOf(MATRIX, SCHEMA, EXPECTATIONS)
    const known = Object.keys(inputs).filter((name) => record.inputs?.[name])
    problems.push(...known.filter((name) => record.inputs[name] !== inputs[name]).map((name) => `the run was made with another ${name}`))
    const lacks = [...(bound ? [] : ["bound"]), ...(known.length === Object.keys(inputs).length ? [] : ["inputs"])]
    return { kept: { program, candidate, run, scenes: scenes.map(({ scene }) => scene), observations, printed }, output, problems, lacks }
  }
  // How the two runs of 29 December were written down. What the program printed stands in the first problem, after how it ended: its output,
  // and then its errors.
  const old: { buildId: string; revision: string | null; run: string; scenes: string[]; facts: Observation[]; problems: string[] } = JSON.parse(read("by-name.json"))
  const [, exit, said] = new RegExp(`^${PROGRAMS[0]} ended with (\\d+|null):\\n([^]*)$`).exec(old.problems[0] ?? "") ?? []
  const counted = existsSync(join(folder, "facts")) ? readdirSync(join(folder, "facts")).toSorted().map((file) => JSON.parse(read(join("facts", file)))) : []
  const candidate = { buildId: old.buildId, ...(old.revision ? { sourceCommit: old.revision } : {}) }
  const run = { id: old.run, ...(exit === undefined ? {} : { exit: exit === "null" ? null : Number(exit) }), problems: old.problems.slice(said === undefined ? 0 : 1) }
  const problems = isDeepStrictEqual(counted, old.facts) ? [] : ["the facts beside the record are not those in it"]
  return { kept: { candidate, run, scenes: old.scenes, observations: old.facts, printed: said === undefined ? {} : { stdout: said, stderr: "" } }, problems, lacks: ["bound", "inputs"] }
}

const REPLAY = SCENES_FILE.replace(".json", ".replay-")
/** Judges the run that is kept in `folder` once more, as one of `candidate` where that is given, and writes that down beside it. What was there stays as it is. */
export function replay(folder: string, candidate?: Package): { file: string; record: SceneRecord } {
  const digests: Record<string, string> = {}
  const { kept, output, problems, lacks } = keptIn(folder, (file) => {
    const raw = readFileSync(join(folder, file))
    digests[file] = hash(raw)
    return raw.toString()
  })
  for (const { name, is, not } of candidate ? anotherPackage(kept.candidate, candidate) : []) {
    if (is === undefined) lacks.push(name)
    else problems.push(`the run is of another package: ${name} ${is}, not ${not}`)
  }
  const record = recordOf(kept, { ...(output ? { output } : {}), replayOf: digests }, { problems, lacks })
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
