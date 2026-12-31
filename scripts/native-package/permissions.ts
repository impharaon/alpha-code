// What is found of the scenes of the permissions on a candidate (`execution-permissions.md` §6 of the upgrade): one record for each
// item of `permission-acceptance.json`, in the form of `permission-evidence.schema.json`.
//
// What has to happen was written down before any run, in `permission-expectations.json`. A scene says only what it counted and saw. Everything
// else of a record follows from the two and from the package, so that a record is checked by making it once more: one of another package, one
// that is missing and two that changed places are all found by that. The form alone proves nothing.
import { createRequire } from "node:module"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { otherPackage, type Subject } from "./benchmarks"
import expectationsJson from "./permission-expectations.json"

const BASELINE = join(import.meta.dirname, "../native-architecture/baseline")
const baseline = (name: string) => JSON.parse(readFileSync(join(BASELINE, name), "utf8"))
export const MATRIX: Matrix = baseline("permission-acceptance.json")
export const SCHEMA: object = baseline("permission-evidence.schema.json")
export const EXPECTATIONS = expectationsJson as unknown as Expectations
export const EVIDENCE_FILE = "permission-evidence.json"

type Tier = "read" | "ask" | "auto" | "unsandboxed"
type Fact = string | number | boolean | { atLeast: number } | Record<string, unknown>
interface Scene {
  id: string
  refs: string[]
  tasks: string[]
  tier: Tier | "each" | "fromTo"
  grant: string
  actor: string
  network: string
  target: string
  event: string
  concurrency: string
  platform: string
  observe: string
}
export interface Matrix {
  tiers: Tier[]
  cases: Scene[]
}
/** `samples` are cases that ran on the released client. `changed` names the decision by which the native client does something else. */
interface Legacy {
  samples: string[]
  changed?: string
}
export interface Expected {
  clauses: string[]
  expected: string
  facts: Record<string, Fact>
  /** The tiers where the scene has another one after it than before. */
  from?: Tier
  to?: Tier
  /** Why nothing can be run for it here. It goes to `T25`. */
  blocked?: string
  /** Why its end says nothing for sure even when all facts are as expected. */
  noClaim?: string
  legacy?: Legacy
  /** The cases there are, as `file::name`; `in` names the lane whose head has one that is not here yet. */
  covered?: { test: string; level: string; lacks?: string; in?: string }[]
  /** The scene that counts the facts on a candidate, as `file::name`. */
  scene?: string
  defect?: { before: string; fix: string; after: string; integrated: string }
}
export interface Expectations {
  /** The release the samples are of, and its commit. */
  released: string
  tiers: Record<Tier, Record<string, Fact>>
  scenes: Record<string, Expected>
}
export interface Item {
  scene: Scene
  from: Tier
  to: Tier
}
/** What a scene counted for one item. `run` is the run of the command that asked for it. */
export interface Observation {
  item: string
  from: Tier
  to: Tier
  run: string
  scene: string
  environment: string
  seen: string
  facts: Record<string, unknown>
  /** What becomes of a difference that was found: its task and what is done. */
  disposal?: string
}
export type Evidence = Record<string, string | object> & { compatibility: string; correctness: string }
/** The package the records are of, down to the Node it brings and the digest of the list of everything in its engine. */
export interface Package extends Subject {
  node: string
  engineManifestSha256: string
}
export interface Report {
  candidate: Package
  /** `problems` is what went wrong beside the scenes, such as a file of the developer that was opened. */
  run: { id: string; testProgramSha256: string; problems: string[] }
  inputs: Record<string, string>
  observations: Observation[]
  records: Evidence[]
}

const sha256 = (value: unknown) => new Bun.CryptoHasher("sha256").update(JSON.stringify(value)).digest("hex")
export const keyOf = (item: { from: Tier; to: Tier } & ({ scene: Scene } | { item: string })) =>
  `${"item" in item ? item.item : item.scene.id}/${item.from}-${item.to}`

/** Every item of the matrix, in its order: all pairs of tiers, each tier, or the one the scene names. */
export function itemsOf({ tiers, cases }: Matrix, { scenes }: Expectations): Item[] {
  return cases.flatMap((scene) => {
    if (scene.tier === "fromTo") return tiers.flatMap((from) => tiers.map((to) => ({ scene, from, to })))
    if (scene.tier === "each") return tiers.map((tier) => ({ scene, from: tier, to: tier }))
    const { from = scene.tier, to = scene.tier } = scenes[scene.id] ?? {}
    return [{ scene, from, to }]
  })
}

/** The facts of `item`, with what its tiers do in place of their names. */
export function factsOf({ scene, from, to }: Item, { tiers, scenes }: Expectations): Record<string, Fact> {
  const tierNamed = (fact: Fact) => {
    const named = typeof fact === "string" ? /^tier:(.+)$/.exec(fact)?.[1] : undefined
    return named === undefined ? fact : tiers[(named === "from" ? from : named === "to" ? to : named) as Tier]
  }
  return Object.fromEntries(Object.entries(scenes[scene.id]!.facts).map(([name, fact]) => [name, tierNamed(fact)]))
}

const isBound = (fact: unknown): fact is { atLeast: number } => typeof fact === "object" && fact !== null && "atLeast" in fact
/** Where `found` is not as `wanted`, each with its name. A fact that nobody asked for counts as well: it was not expected. */
export function differences(wanted: unknown, found: unknown, name = ""): string[] {
  if (isBound(wanted)) return typeof found === "number" && found >= wanted.atLeast ? [] : [`${name}：应至少为 ${wanted.atLeast}，实为 ${JSON.stringify(found) ?? "没有数到"}`]
  if (typeof wanted === "object" && wanted !== null) {
    const seen = typeof found === "object" && found !== null ? (found as Record<string, unknown>) : {}
    const inner = (part: string) => (name ? `${name}.${part}` : part)
    return [...new Set([...Object.keys(wanted), ...Object.keys(seen)])].flatMap((part) =>
      part in wanted ? differences((wanted as Record<string, unknown>)[part], seen[part], inner(part)) : [`${inner(part)}：没有约定，实为 ${JSON.stringify(seen[part])}`],
    )
  }
  return isDeepStrictEqual(wanted, found) ? [] : [`${name}：应为 ${JSON.stringify(wanted)}，实为 ${JSON.stringify(found) ?? "没有数到"}`]
}

/** In what `one` names another package than `candidate`, down to its Node and the list of its engine. */
export const anotherPackage = (one: Partial<Package>, candidate: Package) => [
  ...otherPackage(one, candidate),
  ...(["node", "engineManifestSha256"] as const).filter((name) => one[name] !== candidate[name]).map((name) => ({ name, is: one[name], not: candidate[name] })),
]

/** The package in one line, by everything that tells it from another. */
const candidateLine = ({ platform, sourceCommit, engine, engineManifestSha256, buildId, sdkMode, node, bundleSha256 }: Package) =>
  JSON.stringify({ platform, sourceCommit, engine, engineManifestSha256, buildId, sdkMode, node, bundleSha256 })

/** The record of `item`: what was expected, what `seen` says, and both conclusions. */
export function recordOf(item: Item, candidate: Package, expectations: Expectations, seen?: Observation): Evidence {
  const { scene, from, to } = item
  const { clauses, expected, blocked, noClaim, legacy, defect } = expectations.scenes[scene.id]!
  const wrong = seen ? differences(factsOf(item, expectations), seen.facts) : []
  const open = blocked ?? (seen ? undefined : "这个候选包上没有取到这一项的结果。")
  const correctness = open !== undefined ? "unverified" : wrong.length > 0 ? "fail" : noClaim ? "unverified" : "pass"
  const compatibility = open !== undefined || !legacy ? "unverified" : wrong.length > 0 ? "fail" : "pass"
  const reasons = [open, ...(open === undefined ? [wrong.length === 0 ? noClaim : undefined, legacy ? undefined : "没有找到正式版的样本。"] : [])].filter((reason) => reason !== undefined)
  const difference = [
    ...wrong,
    ...(wrong.length > 0 ? [`处置：${seen?.disposal ?? "待定"}`] : []),
    ...(legacy?.changed ? [`和正式版不同，按决定改变：${legacy.changed}`] : []),
  ]
  return {
    caseId: scene.id,
    revision: `impharaon/alpha-code@${candidate.sourceCommit}`,
    entrypoint: seen?.scene ?? "没有运行",
    platform: blocked ? scene.platform : String(candidate.platform),
    environment: seen?.environment ?? "没有运行",
    subject: scene.actor,
    scope: `网络 ${scene.network}，目标 ${scene.target}，并发 ${scene.concurrency}`,
    precondition: `许可 ${scene.grant}，事件 ${scene.event}`,
    authority: clauses.join("，"),
    legacyReference: legacy?.samples.length ? `${legacy.samples.join("，")} @ ${expectations.released}` : legacy?.changed ? "按决定改变" : "没有找到",
    independentExpectation: `${expected} ${JSON.stringify(factsOf(item, expectations))}`,
    observed: seen ? `${seen.seen} ${JSON.stringify(seen.facts)}` : "没有运行",
    evidence: seen ? `${EVIDENCE_FILE}#observations/${keyOf(seen)} sha256:${sha256(seen)}` : "没有",
    difference: difference.join("；") || "没有",
    ownerTask: blocked ? "T25" : scene.tasks[0]!,
    fromTier: from,
    toTier: to,
    compatibility,
    correctness,
    ...(reasons.length > 0 ? { blockedReason: reasons.join(" ") } : {}),
    candidate: candidateLine(candidate),
    ...(defect ? { defect } : {}),
  }
}

/** What the conclusions rest on beside the run: a changed expectation needs new records, as a changed product does. */
export const inputsOf = (matrix: Matrix, schema: object, expectations: Expectations) => ({
  matrix: sha256(matrix), schema: sha256(schema), expectations: sha256(expectations),
})

export function reportOf(candidate: Package, run: Report["run"], observations: Observation[], matrix = MATRIX, schema = SCHEMA, expectations = EXPECTATIONS): Report {
  const seen = new Map(observations.map((one) => [keyOf(one), one]))
  const records = itemsOf(matrix, expectations).map((item) => recordOf(item, candidate, expectations, seen.get(keyOf(item))))
  return { candidate, run, inputs: inputsOf(matrix, schema, expectations), observations, records }
}

const Ajv = createRequire(join(import.meta.dirname, "../../packages/codepuppy-contracts-consumer/package.json"))("ajv/dist/2020")
const named = (record: Evidence | undefined) => (record ? `${record.caseId}/${record.fromTier}-${record.toTier}` : "nothing")

/** Everything because of which `report` says nothing of `candidate`. What failed is no such thing: that is what a record is for. */
export function reportProblems(report: Report, candidate: Package, matrix = MATRIX, schema = SCHEMA, expectations = EXPECTATIONS): string[] {
  const problems = [...anotherPackage(report.candidate, candidate).map(({ name, is, not }) => `the records are of another package: ${name} ${is}, not ${not}`), ...report.run.problems]
  const inputs: Record<string, string> = inputsOf(matrix, schema, expectations)
  for (const name of Object.keys(inputs)) if (report.inputs?.[name] !== inputs[name]) problems.push(`the records were made with another ${name}`)

  const items = itemsOf(matrix, expectations)
  const keys = new Set(items.map(keyOf))
  const seen = new Map<string, Observation>()
  for (const one of report.observations) {
    const key = keyOf(one)
    if (!keys.has(key)) problems.push(`${key} was observed and is no item`)
    if (seen.has(key)) problems.push(`${key} was observed twice`)
    if (one.run !== report.run.id) problems.push(`${key} was observed in another run`)
    if (one.scene !== expectations.scenes[one.item]?.scene) problems.push(`${key} was observed by ${one.scene}, which is not its scene`)
    seen.set(key, one)
  }

  const valid = new Ajv({ allErrors: true }).compile(schema)
  if (report.records.length !== items.length) problems.push(`there are ${report.records.length} records for ${items.length} items`)
  for (const [at, item] of items.entries()) {
    const [key, record] = [keyOf(item), report.records[at]]
    if (!record || named(record) !== key) {
      problems.push(`${key} has no record in its place, but ${named(record)}`)
      continue
    }
    if (!valid(record)) problems.push(`${key} is not in the form of a record: ${valid.errors.map((error: { instancePath: string; message: string }) => `${error.instancePath} ${error.message}`).join(", ")}`)
    const made = recordOf(item, candidate, expectations, seen.get(key))
    const changed = [...new Set([...Object.keys(made), ...Object.keys(record)])].filter((name) => !isDeepStrictEqual(made[name], record[name]))
    if (changed.length > 0) problems.push(`${key} does not say what was found for it: ${changed.join(", ")}`)
  }
  return problems
}

/** The items nobody has a scene for, and what there is of each. */
export const missing = (matrix = MATRIX, expectations = EXPECTATIONS) =>
  itemsOf(matrix, expectations).filter(({ scene }) => !expectations.scenes[scene.id]!.scene && !expectations.scenes[scene.id]!.blocked)
