// What the runs of the T25 matrix come to, what is wrong with a report of them, and which package it speaks of. The matrix itself, its
// invariants and how many samples a percentile needs are the frozen contract's (`scripts/native-architecture/baseline/runtime-benchmarks.json`).
import { createHash } from "node:crypto"
import { isDeepStrictEqual } from "node:util"
import contract from "../native-architecture/baseline/runtime-benchmarks.json"
import { CHANNELS, ENGINE_DIRECTORY, ENGINE_FILES, RUNTIME_MANIFEST, appBundle, bundleDigest, type BundleFile, type Channel } from "./candidate"

export { contract }

export type Start = "cold" | "warm"
export interface Population {
  plugins: number
  connectors: number
  providers: number
}
/** The engine inside a package, as its runtime manifest names it: the version, the build, and what that build asks models through. */
export interface Engine {
  engine: string
  buildId?: string
  sdkMode?: string
}
/** What is measured: one package. Another one is another subject, however equal the source of both is. */
export interface Subject extends Engine {
  platform?: string
  /** Which application it is: its name, and so where its engine lies, is that of its channel. */
  channel?: Channel
  sourceCommit: string
  /** The ids of all it was made from at that commit, by path (`INPUTS`). A squashed commit is gone, they are not. */
  productTrees?: Record<string, string>
  /** What of it lay there otherwise when this package was tried: the programs that try it can be newer. */
  changedInputs?: string[]
  bundleSha256: string
}
/** What one run was given, taken from its own copies before it began. */
export interface Ran extends Engine {
  bundleSha256: string
  testProgramSha256: string
  inputSha256: string
}
/** What tells one package from another. The trees of its source do not: they are what two packages can share. */
const IDENTITY = ["platform", "engine", "buildId", "sdkMode", "sourceCommit", "bundleSha256"] as const
type Named = Partial<Record<(typeof IDENTITY)[number], unknown>>
/** In what `one` names another package than `other`. Every evidence of a package is held to it by this and nothing else. */
export const otherPackage = (one: Named | undefined, other: Named | undefined) =>
  IDENTITY.filter((name) => one?.[name] !== other?.[name]).map((name) => ({ name, is: one?.[name], not: other?.[name] }))

const engineOf = ({ engine, buildId, sdkMode }: Engine): Engine => ({ engine, buildId, sdkMode })
/** The package at hand: its digests as `candidate` notes them, and its engine as `runtime`, the manifest inside of it, says. */
export const subjectOf = <T extends Omit<Subject, keyof Engine>>(candidate: T, runtime: Engine, made: Pick<Subject, "productTrees" | "changedInputs">) =>
  ({ ...candidate, ...engineOf(runtime), ...made })
/** What a run is given: `files`, the copy of the application it starts, and the program that drives it. */
export function ranOf(files: readonly BundleFile[], testProgramSha256: string): Ran {
  const runtime = files.find((file) => file.path === `${ENGINE_DIRECTORY}/${RUNTIME_MANIFEST}`)
  if (!runtime) throw new Error(`the copy of the application has no ${RUNTIME_MANIFEST}`)
  return { bundleSha256: bundleDigest(files), testProgramSha256, inputSha256: INPUT_SHA256, ...engineOf(JSON.parse(runtime.bytes.toString("utf8"))) }
}
/** One process: what the test program measured, or why there is nothing. */
export interface Run {
  run: number
  ran?: Ran
  failure?: string
  timedOut?: boolean
  measured?: Measured
}
export interface Measured {
  /** What the run was told to have. `found` is what was there. */
  population: Population
  /** The packages that come with the application, as the list inside it names them. */
  preinstalled?: string[]
  /** The engine that answered, as the test program started it. */
  engine: { source: string; entry: string }
  /** `preinstalled` are those of the packages that come with the application that were installed. */
  found: { installed: Population; preinstalled?: string[]; connectorsKnownToTheEngine: number; connectorsStarted: number }
  milestones: Record<string, number>
  durationsMs: Record<string, number>
  loopbackObservedMs: Record<string, number>
  connections: {
    engine: { accepted: number; requests: number; eventStreams: number; bridgeChecks: number; openWhileWorking: number }
    gateway: { accepted: number; requests: number; tunnels: number }
  }
  resources: Record<string, Record<string, number>>
  counters: Record<string, number>
  /** What the engine measured of its model steps by its own clock. Not there when it told of none: that is no zero. */
  enginePermission?: { modelSteps: number; contested: number; stepsMs: number[]; cacheResults: PermissionCache[] }
  zeroPerRun: Record<string, number | null>
  zeroPerRunParts: Record<string, Record<string, number>>
  [other: string]: unknown
}

const PERMISSION_CACHE = ["hit", "miss", "bypass"] as const
type PermissionCache = (typeof PERMISSION_CACHE)[number]
/**
 * What the engine says of itself (native upgrade design §4.3 ⑥), apart from the durations the desktop takes: `permissionContext` would be
 * a lookup of the desktop's own, and neither stands for the other.
 */
export const ENGINE_SPANS = {
  enginePermission: {
    source: "engine.permission.v1",
    includes: "one sample for each model step: the rules and the tools the engine puts together, and what the policy leaves of them; without waiting for a person, the network, starting tools and running them",
  },
} as const

/** The cells of the matrix, the combined one included. */
export const POPULATIONS: Population[] = [
  ...contract.pluginCounts.map((plugins) => ({ plugins, connectors: 0, providers: 0 })),
  { plugins: contract.combined.plugins, connectors: contract.combined.connectors, providers: contract.combined.providers },
]
export const cellName = ({ plugins, connectors, providers }: Population) =>
  connectors + providers === 0 ? `${plugins}` : `${plugins}+${connectors}+${providers}`

/** What every report of this contract was measured with: the matrix, and what is sent. */
export const INPUT_SHA256 = createHash("sha256")
  .update(JSON.stringify([contract.startup, POPULATIONS, contract.combined.message]))
  .digest("hex")

type Duration = keyof typeof contract.durationsMs

/**
 * Where each duration of the contract was measured. The ones `durationsMs` holds are taken inside the desktop, at the contract's own
 * milestones. The others begin or end inside the engine, which tells the desktop nothing of it, so the servers and the command of the
 * test say when they saw it: `loopbackObservedMs` holds those under names of their own, and each is longer than what it stands for.
 */
export const SPANS: Record<Duration, { source: "contractMilestones" | "loopbackObserved" | "notOccurred"; as?: string[]; includes: string }> = {
  coldFrame: { source: "contractMilestones", includes: "loading the program, the stand-ins of the test, and a frame without a window; ProcessEntry is when the runner started the process" },
  warmFrame: { source: "contractMilestones", includes: "the same as coldFrame" },
  interactive: { source: "contractMilestones", includes: "the same as coldFrame, the first press and the frame that answers it" },
  admission: { source: "contractMilestones", includes: "the desktop's request to its engine and the engine's durable answer, as in the product" },
  permissionContext: { source: "notOccurred", includes: "the desktop looks nothing up before a send; what the engine takes for it is enginePermission" },
  localBeforeModel: { source: "loopbackObserved", as: ["sendToModelServerObservedMs"], includes: "BeforeModelDispatch is seen when the model server on this computer has read the request: with the engine's turn and the loopback transport" },
  firstToolAcquire: { source: "loopbackObserved", as: ["firstModelRequestToToolProcessObservedMs"], includes: "ToolRequested is seen when the model server has read the request it answers with the call, LeaseAcquired by the first instruction of the command itself: with the answer's transport, the engine's turn and the start of the process" },
  firstTool: { source: "loopbackObserved", as: ["firstModelRequestToToolProcessObservedMs", "firstToolProcessToNextModelObservedMs"], includes: "ToolCompleted is seen when the model server has read the next request: both spans together, with the engine's turn after the tool" },
  repeatToolAcquire: { source: "loopbackObserved", as: ["repeatModelRequestToToolProcessObservedMs"], includes: "the same as firstToolAcquire, for the second call" },
  repeatTool: { source: "loopbackObserved", as: ["repeatModelRequestToToolProcessObservedMs", "repeatToolProcessToNextModelObservedMs"], includes: "the same as firstTool, for the second call" },
}
/** A report of version 2 is of a desktop that still looked its packages up before each send. */
const spansOf = (schemaVersion: number): typeof SPANS =>
  schemaVersion === 2 ? { ...SPANS, permissionContext: { source: "contractMilestones", includes: "nothing else" } } : SPANS
const DESKTOP = (Object.keys(SPANS) as Duration[]).filter((name) => SPANS[name].source !== "loopbackObserved")
const OBSERVED = [...new Set(Object.values(SPANS).flatMap((span) => span.as ?? []))]

/** The nearest rank: a value that was measured, never one in between. */
export function percentile(samples: readonly number[], percent: number) {
  const sorted = samples.toSorted((a, b) => a - b)
  return sorted[Math.max(0, Math.ceil((percent / 100) * sorted.length) - 1)]!
}

export function summary(samples: readonly number[]) {
  const { p50, p95 } = contract.percentileMinSamples
  return {
    samples,
    n: samples.length,
    p50: samples.length >= p50 ? percentile(samples, 50) : `insufficientSamples (<${p50})`,
    /** Not there at all below its samples: nobody can take a word for a number then. */
    ...(samples.length >= p95 ? { p95: percentile(samples, 95) } : {}),
  }
}
type Summary = ReturnType<typeof summary>

const NOT_APPLICABLE = "notApplicable"
const over = (runs: readonly Measured[], value: (run: Measured) => number | undefined) => {
  const samples = runs.map(value).filter((sample): sample is number => typeof sample === "number")
  return samples.length === 0 ? NOT_APPLICABLE : summary(samples)
}
/** Every step of every run, and the same apart by what the engine still had of an earlier one. */
const enginePermission = (runs: readonly Measured[]) => {
  const steps = runs.flatMap(({ enginePermission: of }) => (of?.stepsMs ?? []).map((ms, index) => ({ ms, cache: of!.cacheResults[index] })))
  const summed = (of: typeof steps) => (of.length === 0 ? NOT_APPLICABLE : summary(of.map(({ ms }) => ms)))
  return { all: summed(steps), ...Object.fromEntries(PERMISSION_CACHE.map((cache) => [cache, summed(steps.filter((step) => step.cache === cache))])) }
}
const keysOf = (runs: readonly Measured[], part: (run: Measured) => object) => [...new Set(runs.flatMap((run) => Object.keys(part(run))))]

/** One cell: every run of `population` that began `start`. */
export function cell(population: Population, start: Start, runs: readonly Run[]) {
  const measured = runs.flatMap((run) => run.measured ?? [])
  const frame = (wanted: Start) => (start === wanted ? over(measured, (run) => run.durationsMs.frame) : NOT_APPLICABLE)
  const durations = DESKTOP.map((name) => {
    if (name === "coldFrame") return [name, frame("cold")]
    if (name === "warmFrame") return [name, frame("warm")]
    const taken = over(measured, (run) => run.durationsMs[name])
    return [name, taken === NOT_APPLICABLE && SPANS[name].source === "notOccurred" ? "notOccurred" : taken]
  })
  const others = keysOf(measured, (run) => run.durationsMs).filter((name) => name !== "frame" && !(name in contract.durationsMs))
  const phases = keysOf(measured, (run) => run.resources)
  return {
    population,
    start,
    runs: runs.length,
    failures: runs.filter((run) => run.failure && !run.timedOut).length,
    timeouts: runs.filter((run) => run.timedOut).length,
    /** Taken at the milestones of the contract. */
    durationsMs: Object.fromEntries(durations) as Record<string, Summary | string>,
    /** Said by the engine: `engineSpans` says what it is. */
    ...(measured.some((run) => run.enginePermission) ? { engineMs: { enginePermission: enginePermission(measured) } } : {}),
    /** Seen from outside the engine: `spans` says what each stands for. */
    loopbackObservedMs: Object.fromEntries(OBSERVED.map((name) => [name, over(measured, (run) => run.loopbackObservedMs[name])])),
    /** Measured beside the contract's durations. */
    otherDurationsMs: Object.fromEntries(others.map((name) => [name, over(measured, (run) => run.durationsMs[name])])),
    milestonesMs: Object.fromEntries(keysOf(measured, (run) => run.milestones).map((name) => [name, over(measured, (run) => run.milestones[name])])),
    resources: Object.fromEntries(
      phases.map((phase) => [phase, Object.fromEntries(keysOf(measured, (run) => run.resources[phase]!).map((name) => [name, over(measured, (run) => run.resources[phase]![name])]))]),
    ),
    counters: Object.fromEntries(keysOf(measured, (run) => run.counters).map((name) => [name, over(measured, (run) => run.counters[name])])),
    /** Every run by itself: a sum would hide which one broke it. */
    zeroPerRun: Object.fromEntries(contract.zeroPerRun.map((name) => [name, measured.map((run) => run.zeroPerRun[name] ?? null)])),
  }
}
export type Cell = ReturnType<typeof cell>

export interface Report {
  /** Since 2 every run says what it ran, and since 4 which packages come with the application; since 3 the desktop looks nothing up before a send. */
  schemaVersion: number
  machine: { platform: string }
  timingGate: string
  minimumRuns: number
  runsPerCell: number
  spans: typeof SPANS
  /** Not there in a report of a candidate whose engine could not say it. */
  engineSpans?: typeof ENGINE_SPANS
  candidate: Subject & { build: string; testProgramSha256?: string }
  cells: Cell[]
  raw: Array<Run & { population: Population; start: Start }>
}

const total = (parts: object) => Object.values(parts).reduce((sum: number, part) => sum + (typeof part === "number" ? part : NaN), 0)
const plain = (value: unknown) => JSON.parse(JSON.stringify(value ?? null)) as unknown

/** Where the engine of the package of `report` lies. */
const packagedEntry = ({ candidate }: Report) => `/${candidate?.channel && appBundle(candidate.channel)}/${ENGINE_DIRECTORY}/${ENGINE_FILES.entry}`
const SHA256 = /^[0-9a-f]{64}$/
const short = (digest: unknown) => (typeof digest === "string" && SHA256.test(digest) ? `${digest.slice(0, 8)}…` : String(digest))

/** Why the runs of `report` are not all of the package, the test program and the input it names. */
function ranProblems({ schemaVersion, machine, candidate, raw = [] }: Report) {
  const problems: string[] = []
  const expect = (holds: unknown, problem: string) => void (holds || problems.push(problem))
  const { bundleSha256, testProgramSha256, engine, buildId, sdkMode } = candidate ?? {}
  expect([2, 3, 4].includes(schemaVersion), `the report has the version ${schemaVersion}`)
  expect(candidate?.platform && machine?.platform === candidate.platform, `a package for ${candidate?.platform} was measured on ${machine?.platform}`)
  expect(candidate?.build === "release", `it was measured on a ${candidate?.build} build`)
  for (const [what, digest] of Object.entries({ package: bundleSha256, "test program": testProgramSha256 })) expect(SHA256.test(digest ?? ""), `the digest of the ${what} is ${digest}`)
  expect(engine, "the report does not say which engine is in its package")
  expect(CHANNELS.some((channel) => channel === candidate?.channel), `the report is of the channel ${candidate?.channel}`)
  for (const [what, name, wanted] of [
    ["the package", "bundleSha256", bundleSha256],
    ["the engine", "engine", engine],
    ["the build", "buildId", buildId],
    ["the mode", "sdkMode", sdkMode],
    ["the test program", "testProgramSha256", testProgramSha256],
    ["the input", "inputSha256", INPUT_SHA256],
  ] as const)
    for (const [ran, runs] of Map.groupBy(raw, (run) => run.ran?.[name]))
      expect(ran !== undefined && ran === wanted, `${runs.length} runs were of ${what} ${short(ran)}, and the report is of ${short(wanted)}`)
  return problems
}

/** What a kept report still says of `candidate`, and why it is not more. */
export interface Standing {
  /** None is left exactly when the numbers are this package's. */
  problems: string[]
  /** What the source of both shows. That needs equal trees and no equal package, and is said so. */
  code: "of this package" | "reused: the product trees are equal" | "none: the product trees differ"
}
export function standing(report: Report, candidate: Subject): Standing {
  const measured = report.candidate
  const trees = [measured.productTrees, candidate.productTrees]
  const equal = trees.every((tree) => Object.keys(tree ?? {}).length > 0) && isDeepStrictEqual(trees[0], trees[1])
  const code = measured.bundleSha256 === candidate.bundleSha256 ? "of this package" : equal ? "reused: the product trees are equal" : "none: the product trees differ"
  const problems = otherPackage(measured, candidate).map(({ name, is, not }) => `was measured on ${name} ${is}, and this is ${not}`)
  if (!equal) problems.push(`was measured on the trees ${JSON.stringify(trees[0])}, and these are ${JSON.stringify(trees[1])}`)
  return { problems, code }
}

/** Why one run is no proof of its cell. Everything here is read from what the run itself saw, not from what it was summed up to. */
function runProblems(population: Population, { failure, timedOut, measured }: Run, entry: string, spans: typeof SPANS, engineSpans: boolean, named: boolean) {
  const problems: string[] = []
  const expect = (holds: unknown, problem: string) => void (holds || problems.push(problem))
  if (failure || timedOut || !measured) return [`it failed: ${failure ?? "nothing was measured"}`]
  const { engine: started, found, preinstalled = [], connections, counters, zeroPerRun, zeroPerRunParts } = measured
  expect(started?.source === "candidate" && started.entry?.endsWith(entry), `the engine that answered is ${JSON.stringify(started)}, and not a candidate's`)
  expect(isDeepStrictEqual(measured.population, population), `it was told to have ${JSON.stringify(measured.population)}`)
  expect(isDeepStrictEqual(found?.installed, population), `it had ${JSON.stringify(found?.installed)}`)
  expect(found?.connectorsKnownToTheEngine === population.connectors, `the engine knew ${found?.connectorsKnownToTheEngine} connectors of ${population.connectors}`)
  expect(found?.connectorsStarted === 0, `${found?.connectorsStarted} connectors were started`)
  expect(!named || measured.preinstalled, "it does not say which packages come with the application")
  expect(isDeepStrictEqual(found?.preinstalled ?? [], preinstalled), `of ${JSON.stringify(preinstalled)}, which come with the application, it had ${JSON.stringify(found?.preinstalled)}`)
  const packages = population.plugins + population.connectors + preinstalled.length
  expect(counters?.manifestScans === packages, `${counters?.manifestScans} manifests were read of ${packages} packages`)

  const { engine, gateway } = connections ?? {}
  expect(engine && engine.accepted === engine.requests + engine.eventStreams + engine.bridgeChecks, `the connections to the engine are ${JSON.stringify(engine)}`)
  expect(engine?.eventStreams === 1 && engine.openWhileWorking === 1, `the event streams are ${JSON.stringify(engine)}`)
  expect(gateway && gateway.accepted > 0 && gateway.accepted === gateway.requests + gateway.tunnels, `the connections to the gateway are ${JSON.stringify(gateway)}`)

  for (const [what, counts] of Object.entries({ zeroPerRun, zeroPerRunParts }))
    expect(isDeepStrictEqual(Object.keys(counts ?? {}).toSorted(), contract.zeroPerRun.toSorted()), `${what} counts ${Object.keys(counts ?? {}).join(", ")}`)
  for (const name of contract.zeroPerRun) {
    const [count, parts] = [zeroPerRun?.[name], zeroPerRunParts?.[name] ?? {}]
    expect(count === 0 && Object.keys(parts).length > 0 && total(parts) === 0, `${name} is ${JSON.stringify(count)}, of ${JSON.stringify(parts)}`)
  }
  for (const [what, names, times] of [["durationsMs", ["frame", ...DESKTOP.filter((name) => !name.endsWith("Frame") && spans[name].source === "contractMilestones")], measured.durationsMs], ["loopbackObservedMs", OBSERVED, measured.loopbackObservedMs]] as const)
    for (const name of names) expect(Number.isFinite(times?.[name]) && times[name]! >= 0, `${what}.${name} is ${times?.[name]}`)
  for (const name of DESKTOP) if (spans[name].source === "notOccurred") expect(!(name in measured.durationsMs), `durationsMs.${name} is ${measured.durationsMs[name]}, and nothing took that time`)
  const said = measured.enginePermission
  expect(!said === !engineSpans, `the engine ${said ? "measured its steps, and the report does not say so" : "told of no model step"}`)
  if (said) {
    const { modelSteps, contested, stepsMs, cacheResults } = said
    expect(contested === 0, `the engine told of ${contested} steps in two ways`)
    expect(modelSteps > 0 && stepsMs?.length === modelSteps && cacheResults?.length === modelSteps, `the engine measured ${stepsMs?.length} of ${modelSteps} model steps`)
    expect(stepsMs?.every((ms) => Number.isFinite(ms) && ms >= 0) && cacheResults?.every((cache) => PERMISSION_CACHE.includes(cache)), `the engine said ${JSON.stringify({ stepsMs, cacheResults })}`)
  }
  return problems
}

/** Every summary in `value`, with its place. */
function summaries(value: unknown, place: string): Array<[string, Summary]> {
  if (typeof value !== "object" || value === null) return []
  if ("samples" in value && Array.isArray(value.samples)) return [[place, value as Summary]]
  return Object.entries(value).flatMap(([name, part]) => summaries(part, `${place}.${name}`))
}

/** Why `report` is no complete, honest record of the matrix. How long something took is no reason. */
export function reportProblems(report: Report) {
  const problems = ranProblems(report)
  const expect = (holds: unknown, problem: string) => void (holds || problems.push(problem))
  expect(report.timingGate === contract.timingGate, `the timing gate is ${report.timingGate}, and nothing calibrated it`)
  expect(isDeepStrictEqual(plain(report.spans), plain(spansOf(report.schemaVersion))), "the report does not say where its durations were measured")
  expect(!report.engineSpans || isDeepStrictEqual(plain(report.engineSpans), plain(ENGINE_SPANS)), "the report does not say what its engine measured")
  const cells = report.cells ?? []
  const raw = report.raw ?? []
  let judged = 0
  for (const population of POPULATIONS)
    for (const start of contract.startup as Start[]) {
      const name = `${cellName(population)} ${start}`
      const here = (one: { population: Population; start: Start }) => cellName(one.population) === cellName(population) && one.start === start
      const [found, runs] = [cells.filter(here), raw.filter(here)]
      judged += runs.length
      if (found.length !== 1) {
        problems.push(`${name}: ${found.length} cells`)
        continue
      }
      const [one] = found as [Cell]
      const numbers = new Set(runs.map((run) => run.run))
      expect(runs.length >= contract.minimumRuns && numbers.size === runs.length, `${name}: ${numbers.size} runs, and it takes ${contract.minimumRuns}`)
      expect(runs.length === report.runsPerCell, `${name}: ${runs.length} runs, and the report says ${report.runsPerCell}`)
      for (const run of runs) problems.push(...runProblems(population, run, packagedEntry(report), spansOf(report.schemaVersion), report.engineSpans !== undefined, report.schemaVersion >= 4).map((problem) => `${name}, run ${run.run}: ${problem}`))
      expect(isDeepStrictEqual(plain(cell(population, start, runs)), plain(one)), `${name}: the cell is not what its raw runs come to`)
    }
  expect(cells.length === POPULATIONS.length * contract.startup.length, `${cells.length} cells`)
  expect(judged === raw.length, `${raw.length - judged} runs belong to no cell`)
  // What was counted has to be the same in every run, or one of them left something out.
  const parts = new Set(raw.flatMap((run) => (run.measured ? [JSON.stringify(Object.entries(run.measured.zeroPerRunParts ?? {}).map(([name, of]) => [name, Object.keys(of).toSorted()]).toSorted())] : [])))
  expect(parts.size <= 1, `the runs counted ${parts.size} different sets of things`)
  for (const [place, { samples, n, p50, p95 }] of summaries({ ...report, raw: undefined }, "report"))
    expect(isDeepStrictEqual(plain(summary(samples)), plain({ samples, n, p50, p95 })), `${place} is not what its samples come to`)
  return problems
}

/** Why the numbers of `report` are not to be shown for `candidate`: they are no record, or one of another package. */
export function carriedProblems(report: Report, candidate: Subject) {
  const { problems, code } = standing(report, candidate)
  return [
    ...reportProblems(report).map((problem) => `T25: ${problem}`),
    ...problems.map((problem) => `T25 ${problem}`),
    ...(problems.length > 0 ? [`T25 has to be measured on this package. Evidence of its code is ${code}`] : []),
  ]
}
